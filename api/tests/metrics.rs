//! What `/metrics` reports from the database (`seslogin::metrics`).

mod common;

use common::{FakeDb, fake_app, seed_location};
use seslogin::client_info::ClientInfo;
use seslogin::db;
use seslogin::metrics::{exposition::Exposition, live};

const NOW: u64 = 1_800_000_000;
const HOUR: u64 = 3600;

fn period(id: &str, location_id: &str, guest: bool, start_time: u64) -> db::Period {
    db::Period {
        id: id.into(),
        person_id: (!guest).then(|| format!("person-{id}")),
        guest_name: guest.then(|| "Gwen Guest".to_string()),
        comment: None,
        location_id: location_id.into(),
        category_id: None,
        start_time,
        end_time: None,
        signed_in_session_id: None,
        signed_out_session_id: None,
        version: 1,
        nitc_event_id: None,
        nitc_participant_id: None,
        nitc_exported_version: None,
        deleted: None,
        created_at: None,
        updated_at: None,
    }
}

fn kiosk(id: &str, location_id: &str, env: &str) -> db::Session {
    db::Session {
        id: id.into(),
        name: format!("Kiosk {id}"),
        location_id: location_id.into(),
        active: true,
        last_contact: Some(NOW - 60),
        client_version: None,
        client_info: Some(ClientInfo {
            env: Some(env.into()),
            ..Default::default()
        }),
        client_info_updated_at: None,
        config: Default::default(),
        healthcheck_url: None,
        key_fingerprint: Some(format!("fp-{id}")),
        key_expires_at: None,
        key_released_at: None,
        retired_at: None,
        version: 1,
        offline_alert: Default::default(),
        created_at: None,
        updated_at: None,
    }
}

async fn scrape(db: &FakeDb) -> String {
    let mut out = Exposition::default();
    live::collect(db, Ok(vec![]), NOW, &mut out).await;
    out.render()
}

fn assert_line(text: &str, line: &str) {
    assert!(
        text.lines().any(|l| l == line),
        "missing {line}\nin\n{text}"
    );
}

#[tokio::test]
async fn signed_in_is_split_by_unit_kind_and_age() {
    let app = fake_app();
    let mut closed = period("closed", "unit-a", false, NOW - HOUR);
    closed.end_time = Some(NOW - 60);
    let mut deleted = period("deleted", "unit-a", false, NOW - HOUR);
    deleted.deleted = Some(NOW);
    for p in [
        period("p1", "unit-a", false, NOW - HOUR),
        period("p2", "unit-a", false, NOW - 2 * HOUR),
        period("p3", "unit-a", false, NOW - 12 * HOUR),
        period("g1", "unit-a", true, NOW - HOUR),
        period("p4", "no-kiosk", false, NOW - HOUR),
        closed,
        deleted,
    ] {
        app.db.periods.lock().unwrap().insert(p.id.clone(), p);
    }
    for k in [kiosk("k1", "unit-a", "prod"), kiosk("k2", "empty", "prod")] {
        app.db.sessions.lock().unwrap().insert(k.id.clone(), k);
    }

    let text = scrape(&app.db).await;
    for line in [
        r#"seslogin_signed_in{age="under_12h",kind="member",location_id="unit-a"} 2"#,
        r#"seslogin_signed_in{age="over_12h",kind="member",location_id="unit-a"} 1"#,
        r#"seslogin_signed_in{age="under_12h",kind="guest",location_id="unit-a"} 1"#,
        // A unit with a kiosk is there at 0; one without appears only while in use.
        r#"seslogin_signed_in{age="under_12h",kind="member",location_id="empty"} 0"#,
        r#"seslogin_signed_in{age="under_12h",kind="member",location_id="no-kiosk"} 1"#,
    ] {
        assert_line(&text, line);
    }
    // Nobody is identified, guests included.
    assert!(
        !text.contains("Gwen") && !text.contains("person-"),
        "{text}"
    );
}

#[tokio::test]
async fn only_working_kiosks_are_reported() {
    let app = fake_app();
    let mut released = kiosk("released", "unit-a", "prod");
    released.key_released_at = Some(NOW);
    let mut deleted = kiosk("deleted", "unit-a", "prod");
    deleted.active = false;
    let mut never_seen = kiosk("never-seen", "unit-a", "prod");
    never_seen.last_contact = None;
    for k in [
        kiosk("k1", "unit-a", "preprod"),
        kiosk("k2", "unit-a", "made up"),
        released,
        deleted,
        never_seen,
    ] {
        app.db.sessions.lock().unwrap().insert(k.id.clone(), k);
    }

    let text = scrape(&app.db).await;
    let contact = NOW - 60;
    assert_line(
        &text,
        &format!(
            r#"seslogin_kiosk_last_contact_timestamp_seconds{{env="preprod",location_id="unit-a",name="Kiosk k1",session_id="k1"}} {contact}"#
        ),
    );
    // A kiosk's own word doesn't become a label.
    assert!(text.contains(r#"env="other""#) && !text.contains("made up"));
    assert_eq!(
        text.lines()
            .filter(|l| l.starts_with("seslogin_kiosk_last_contact_timestamp_seconds{"))
            .count(),
        2,
        "{text}"
    );
}

#[tokio::test]
async fn units_report_their_name_and_last_member_sync() {
    let app = fake_app();
    seed_location(&app, "unit-a", "Test \"A\" Unit");
    seed_location(&app, "unit-b", "Test B Unit");
    seed_location(&app, "closed", "Closed Unit");
    {
        let mut locations = app.db.locations.lock().unwrap();
        locations
            .get_mut("unit-a")
            .unwrap()
            .last_successful_member_sync = Some(NOW - HOUR);
        locations.get_mut("closed").unwrap().enabled = false;
    }

    let text = scrape(&app.db).await;
    assert_line(
        &text,
        r#"seslogin_location_info{location_id="unit-a",name="Test \"A\" Unit"} 1"#,
    );
    assert_line(
        &text,
        &format!(
            r#"seslogin_member_sync_last_success_timestamp_seconds{{location_id="unit-a"}} {}"#,
            NOW - HOUR
        ),
    );
    // Never synced: no timestamp, rather than 1970.
    assert!(!text.contains(r#"timestamp_seconds{location_id="unit-b"}"#));
    assert!(!text.contains("Closed Unit"), "{text}");
}
