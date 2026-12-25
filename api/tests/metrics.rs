//! What `/metrics` reports from the database (`seslogin::metrics`).

mod common;

use std::collections::BTreeSet;

use base64::Engine as _;
use common::{FakeDb, fake_app, seed_location};
use serde_json::json;
use seslogin::client_info::ClientInfo;
use seslogin::cloudwatch_logs::LogsEvent;
use seslogin::db::{self, MetricStore as _};
use seslogin::metrics::{active, exposition::Exposition, ingest, live, stored};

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
async fn units_report_their_name_and_member_sync() {
    let app = fake_app();
    seed_location(&app, "unit-a", "Test \"A\" Unit");
    seed_location(&app, "unit-b", "Test B Unit");
    seed_location(&app, "closed", "Closed Unit");
    {
        let mut locations = app.db.locations.lock().unwrap();
        let unit_a = locations.get_mut("unit-a").unwrap();
        unit_a.last_successful_member_sync = Some(NOW - HOUR);
        unit_a.synced_members = Some(42);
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
    assert_line(&text, r#"seslogin_synced_members{location_id="unit-a"} 42"#);
    // Not counted yet: missing, rather than an empty unit.
    assert!(!text.contains(r#"seslogin_synced_members{location_id="unit-b"}"#));
    assert!(!text.contains("Closed Unit"), "{text}");
}

/// The invocation CloudWatch Logs makes for `lines` logged by `function`.
fn logs_event(function: &str, lines: &[serde_json::Value]) -> LogsEvent {
    log_group_event(&format!("/aws/lambda/{function}"), lines)
}

fn log_group_event(log_group: &str, lines: &[serde_json::Value]) -> LogsEvent {
    let events = Vec::from_iter(lines.iter().enumerate().map(|(i, line)| {
        json!({"id": format!("{log_group}-{i}"), "timestamp": NOW * 1000 + 5, "message": line.to_string()})
    }));
    let batch = json!({
        "messageType": "DATA_MESSAGE",
        "logGroup": log_group,
        "logStream": "stream",
        "logEvents": events,
    });
    let gzipped = seslogin::metrics::http::gzip(&batch.to_string()).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(gzipped);
    serde_json::from_value(json!({"awslogs": {"data": data}})).unwrap()
}

fn api_request(changes: serde_json::Value) -> serde_json::Value {
    let mut line = json!({
        "log_type": "api_request", "status": 200, "cold_start": false,
        "operation_type": "query", "operation_name": "MembersListQuery",
        "auth_outcome": "ok", "latency_ms": 40.0, "graphql_error_count": 0,
        "rru": 2.5, "wru": 0.0,
    });
    for (key, value) in changes.as_object().unwrap() {
        line[key] = value.clone();
    }
    line
}

async fn stored(db: &FakeDb) -> String {
    let mut out = Exposition::default();
    let kiosk_units = BTreeSet::from(["unit-a".to_string()]);
    stored::collect(db, &kiosk_units, NOW, &mut out).await;
    out.render()
}

#[tokio::test]
async fn api_requests_are_counted_once_per_delivery() {
    let app = fake_app();
    let event = logs_event(
        "seslogin-api",
        &[
            api_request(json!({})),
            api_request(json!({"latency_ms": 700.0, "cold_start": true})),
            api_request(json!({"graphql_error_count": 1, "graphql_error_codes": "INTERNAL"})),
            json!({"log_type": "something_else"}),
        ],
    );
    assert_eq!(ingest::ingest(&app.db, &event).await.unwrap(), 3);
    // Lambda retries, and may deliver twice.
    ingest::ingest(&app.db, &event).await.unwrap();

    let text = stored(&app.db).await;
    let op = r#"operation="MembersListQuery",operation_type="query""#;
    for line in [
        format!(
            r#"seslogin_api_requests_total{{{op},result="ok",service="seslogin-api",status="200"}} 2"#
        ),
        format!(
            r#"seslogin_api_requests_total{{{op},result="server_error",service="seslogin-api",status="200"}} 1"#
        ),
        format!(
            r#"seslogin_api_request_duration_seconds_bucket{{le="0.05",{op},service="seslogin-api"}} 2"#
        ),
        format!(
            r#"seslogin_api_request_duration_seconds_bucket{{le="+Inf",{op},service="seslogin-api"}} 3"#
        ),
        format!(r#"seslogin_api_request_duration_seconds_sum{{{op},service="seslogin-api"}} 0.78"#),
        r#"seslogin_api_cold_starts_total{service="seslogin-api"} 1"#.to_string(),
        r#"seslogin_api_dynamodb_units_total{kind="read",service="seslogin-api"} 7.5"#.to_string(),
        r#"seslogin_ingested_events_total{source="seslogin-api"} 3"#.to_string(),
        format!(r#"seslogin_ingested_last_event_timestamp_seconds{{source="seslogin-api"}} {NOW}"#),
        r#"seslogin_collector_success{collector="stored"} 1"#.to_string(),
    ] {
        assert_line(&text, &line);
    }
}

fn attendance(event: &str, method: &str, person_id: Option<&str>) -> serde_json::Value {
    let mut line = json!({
        "log_type": "metric", "event": event, "location_id": "unit-a", "method": method,
        "kind": if person_id == Some("guest") { "guest" } else { "member" },
    });
    if let Some(id) = person_id.filter(|id| *id != "guest") {
        line["person_id"] = id.into();
    }
    line
}

#[tokio::test]
async fn events_count_and_each_member_is_active_once() {
    let app = fake_app();
    let event = logs_event(
        "seslogin-api",
        &[
            attendance("sign_in", "kiosk", Some("alice")),
            attendance("sign_out", "kiosk", Some("alice")),
            attendance("sign_in", "tally", Some("bob")),
            attendance("sign_in", "kiosk", Some("guest")),
            attendance("sign_out", "admin", None),
            json!({
                "log_type": "metric", "event": "login", "site": "member_settings",
                "method": "code", "result": "wrong_code",
            }),
            json!({
                "log_type": "metric", "event": "job_run", "job": "checker",
                "result": "success", "seconds": 1.25,
            }),
            json!({
                "log_type": "metric", "event": "job_run", "job": "dispatcher",
                "result": "failed", "seconds": 2.0,
            }),
            json!({
                "log_type": "metric", "event": "nitc_export", "stage": "event",
                "outcome": "synced",
            }),
        ],
    );
    ingest::ingest(&app.db, &event).await.unwrap();
    app.db
        .record_member_activity("carol", NOW - 2 * HOUR)
        .await
        .unwrap();

    let text = stored(&app.db).await;
    let unit = r#"location_id="unit-a""#;
    for line in [
        format!(r#"seslogin_sign_ins_total{{kind="member",{unit},method="kiosk"}} 1"#),
        format!(r#"seslogin_sign_ins_total{{kind="member",{unit},method="tally"}} 1"#),
        format!(r#"seslogin_sign_ins_total{{kind="guest",{unit},method="kiosk"}} 1"#),
        format!(r#"seslogin_sign_outs_total{{kind="member",{unit},method="kiosk"}} 1"#),
        format!(r#"seslogin_sign_outs_total{{kind="member",{unit},method="admin"}} 1"#),
        // Shown before the first, so that the first counts.
        format!(r#"seslogin_sign_outs_total{{kind="guest",{unit},method="kiosk"}} 0"#),
        r#"seslogin_logins_total{method="code",result="wrong_code",site="member_settings"} 1"#
            .to_string(),
        r#"seslogin_logins_total{method="passkey",result="success",site="admin"} 0"#.to_string(),
        r#"seslogin_job_runs_total{result="success",worker="checker"} 1"#.to_string(),
        r#"seslogin_job_runs_total{result="failed",worker="dispatcher"} 1"#.to_string(),
        r#"seslogin_job_runs_total{result="failed",worker="nitc-export"} 0"#.to_string(),
        r#"seslogin_job_run_seconds_total{worker="checker"} 1.25"#.to_string(),
        format!(r#"seslogin_job_last_success_timestamp_seconds{{worker="checker"}} {NOW}"#),
        r#"seslogin_nitc_exports_total{outcome="synced",stage="event"} 1"#.to_string(),
        r#"seslogin_nitc_exports_total{outcome="assigned",stage="period"} 0"#.to_string(),
        r#"seslogin_active_members{window="5m"} 2"#.to_string(),
        r#"seslogin_active_members{window="1h"} 2"#.to_string(),
        r#"seslogin_active_members{window="8h"} 3"#.to_string(),
        r#"seslogin_active_members{window="30d"} 3"#.to_string(),
    ] {
        assert_line(&text, &line);
    }
    // Not a success, so no time for one.
    assert!(!text.contains(r#"last_success_timestamp_seconds{worker="dispatcher"}"#));
    assert!(!text.contains("alice") && !text.contains("bob"), "{text}");
}

#[tokio::test]
async fn the_backfill_takes_each_members_latest_time_and_never_goes_back() {
    let app = fake_app();
    seed_location(&app, "unit-a", "Test A Unit");
    let day = 24 * HOUR;
    let mut long_ago = period("old", "unit-a", false, NOW - 40 * day);
    long_ago.end_time = Some(NOW - 40 * day + HOUR);
    let mut finished = period("p1", "unit-a", false, NOW - 3 * day);
    finished.end_time = Some(NOW - 3 * day + HOUR);
    let mut later = period("p2", "unit-a", false, NOW - 10 * HOUR);
    later.person_id = finished.person_id.clone();
    // An end time still to come isn't activity in the future.
    later.end_time = Some(NOW + HOUR);
    let known = period("p3", "unit-a", false, NOW - 5 * day);
    for p in [
        long_ago,
        finished,
        later,
        known,
        period("g", "unit-a", true, NOW - HOUR),
    ] {
        app.db.periods.lock().unwrap().insert(p.id.clone(), p);
    }
    app.db
        .record_member_activity("person-p3", NOW - HOUR)
        .await
        .unwrap();

    assert_eq!(active::backfill(&app.db, NOW, true).await.unwrap(), 2);
    assert_eq!(app.db.metrics.lock().unwrap().members.len(), 1);

    assert_eq!(active::backfill(&app.db, NOW, false).await.unwrap(), 2);
    let members = app.db.metrics.lock().unwrap().members.clone();
    assert_eq!(
        members,
        [
            ("person-p1".to_string(), NOW),
            ("person-p3".to_string(), NOW - HOUR)
        ]
        .into()
    );
}

/// An SES event as EventBridge logs it, cut down to a little more than is read.
fn ses_event(event_type: &str, service: Option<&str>) -> serde_json::Value {
    let mut tags = json!({
        "ses:configuration-set": ["seslogin-default"],
        "email_kind": ["tally_code"],
    });
    if let Some(service) = service {
        tags["service"] = json!([service]);
    }
    json!({
        "source": "aws.ses",
        "detail-type": format!("Email {event_type}"),
        "detail": {
            "eventType": event_type,
            "mail": {"destination": ["alice@example.com"], "tags": tags},
        },
    })
}

#[tokio::test]
async fn emails_are_counted_by_what_became_of_them() {
    let app = fake_app();
    let api = Some("seslogin-api");
    let mut bounce = ses_event("Bounce", api);
    bounce["detail"]["bounce"] = json!({"bounceType": "Permanent", "bounceSubType": "General"});
    let mut soft_bounce = ses_event("Bounce", api);
    soft_bounce["detail"]["bounce"] = json!({"bounceType": "Transient"});
    let mut unknown_kind = ses_event("Delivery", api);
    unknown_kind["detail"]["mail"]["tags"]["email_kind"] = json!(["something_new"]);
    let events = [
        ses_event("Delivery", api),
        ses_event("DeliveryDelay", api),
        bounce,
        soft_bounce,
        unknown_kind,
        // Not counted: test's, and one sent by hand.
        ses_event("Delivery", Some("seslogin-test-api")),
        ses_event("Delivery", None),
    ];
    let event = log_group_event("/aws/events/seslogin-ses-events", &events);
    assert_eq!(ingest::ingest(&app.db, &event).await.unwrap(), 5);
    let sent = json!({
        "log_type": "metric", "event": "email", "kind": "tally_code", "result": "accepted",
    });
    ingest::ingest(&app.db, &logs_event("seslogin-api", &[sent]))
        .await
        .unwrap();

    let text = stored(&app.db).await;
    for line in [
        r#"seslogin_emails_total{result="accepted",type="tally_code"} 1"#,
        r#"seslogin_emails_total{result="failed",type="tally_code"} 0"#,
        r#"seslogin_email_events_total{event="delivered",type="tally_code"} 1"#,
        r#"seslogin_email_events_total{event="delayed",type="tally_code"} 1"#,
        r#"seslogin_email_events_total{event="bounced",type="tally_code"} 1"#,
        r#"seslogin_email_events_total{event="soft_bounced",type="tally_code"} 1"#,
        r#"seslogin_email_events_total{event="delivered",type="other"} 1"#,
        r#"seslogin_email_events_total{event="bounced",type="login_code"} 0"#,
        r#"seslogin_ingested_events_total{source="/aws/events/seslogin-ses-events"} 5"#,
    ] {
        assert_line(&text, line);
    }
    assert!(!text.contains("alice"), "{text}");
}
