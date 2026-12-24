//! The offline alert job end to end: who is emailed when a kiosk goes offline and comes
//! back, once per outage, with access checked at send time, and nobody when every kiosk
//! goes quiet at once.
//!
//! Uses the shared `FakeDb` (`tests/common/mod.rs`), whose session writes keep the real
//! conditions, and the recording `mockmail`. Every run is at a fixed `now`.

mod common;

use common::{FakeDb, fake_app, seed_location, seed_user};
use seslogin::client_info::ClientInfo;
use seslogin::kiosk_offline::{self, JobArgs, JobStats};
use seslogin::mail::EmailKind;
use seslogin::{db, mail, mockmail, mockqueue, mockrealtime};

type App =
    seslogin::app::MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

const NOW: u64 = 1_800_000_000;
const MIN: u64 = 60;

fn grant(app: &App, id: &str, admin: &[&str], read_only: &[&str]) {
    let mut users = app.db.users.lock().unwrap();
    let u = users.get_mut(id).unwrap();
    u.location_grants = admin.iter().map(|s| s.to_string()).collect();
    u.location_read_only_grants = read_only.iter().map(|s| s.to_string()).collect();
}

fn kiosk(app: &App, id: &str, last_contact: u64, env: &str, enabled: bool, user_ids: &[&str]) {
    app.db.sessions.lock().unwrap().insert(
        id.to_string(),
        db::Session {
            id: id.to_string(),
            name: format!("Kiosk {id}"),
            location_id: "loc-a".to_string(),
            active: true,
            last_contact: Some(last_contact),
            client_version: None,
            client_info: Some(ClientInfo {
                env: Some(env.to_string()),
                ..Default::default()
            }),
            client_info_updated_at: None,
            config: serde_json::Map::new(),
            healthcheck_url: None,
            key_fingerprint: Some(format!("fp-{id}")),
            key_expires_at: Some(NOW + 14 * 86_400),
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: db::OfflineAlert {
                enabled,
                after_secs: None,
                user_ids: user_ids.iter().map(|s| s.to_string()).collect(),
                alerted_last_contact: None,
            },
            created_at: Some(0),
            updated_at: Some(0),
        },
    );
}

fn session(app: &App, id: &str) -> db::Session {
    app.db.sessions.lock().unwrap()[id].clone()
}

fn check_in(app: &App, id: &str, at: u64) {
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .last_contact = Some(at);
}

/// Unit A, with `admin` (Admin) and `viewer` (Read only) chosen for kiosk `k1`, on
/// preprod with 15 min, last seen at `last_contact`. Four more healthy kiosks keep the
/// global check from firing.
fn setup(last_contact: u64) -> App {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_user(&app, "admin", true);
    seed_user(&app, "viewer", true);
    grant(&app, "admin", &["loc-a"], &[]);
    grant(&app, "viewer", &[], &["loc-a"]);
    kiosk(
        &app,
        "k1",
        last_contact,
        "preprod",
        true,
        &["admin", "viewer"],
    );
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("k1")
        .unwrap()
        .offline_alert
        .after_secs = Some(15 * MIN);
    for i in 2..=5 {
        kiosk(&app, &format!("k{i}"), NOW - MIN, "prod", false, &[]);
    }
    app
}

fn args(now: u64) -> JobArgs {
    JobArgs {
        now,
        dry_run: false,
        session_id_filter: None,
        override_to: None,
    }
}

async fn run(app: &App, now: u64) -> JobStats {
    run_with(app, &app.mail, now).await
}

async fn run_with(app: &App, mailer: &impl mail::Handler, now: u64) -> JobStats {
    let stats = kiosk_offline::run(&app.db, mailer, &args(now))
        .await
        .unwrap();
    assert_eq!(stats.other_failures, 0, "{stats:?}");
    stats
}

fn recipients(app: &App) -> Vec<(String, String)> {
    app.mail
        .sent()
        .into_iter()
        .map(|e| (e.to, e.subject))
        .collect()
}

#[tokio::test]
async fn a_preprod_kiosk_set_to_15_minutes_alerts_once_and_once_more_when_back() {
    let app = setup(NOW - 14 * MIN);
    run(&app, NOW).await;
    assert!(app.mail.sent().is_empty(), "not yet 15 minutes");

    let stats = run(&app, NOW + MIN).await;
    assert_eq!(stats.sent_offline, 2);
    assert_eq!(
        recipients(&app),
        vec![
            (
                "admin@example.com".into(),
                "Kiosk offline: Kiosk k1 at Unit A".into()
            ),
            (
                "viewer@example.com".into(),
                "Kiosk offline: Kiosk k1 at Unit A".into()
            ),
        ]
    );
    let body = &app.mail.sent()[0].body;
    assert!(body.contains("(15 minutes ago)"), "{body}");
    assert!(body.contains("/admin/sessions/k1"), "{body}");
    assert_eq!(
        session(&app, "k1").offline_alert.alerted_last_contact,
        Some(NOW - 14 * MIN)
    );

    // Still offline five and fifty minutes later: nothing more.
    let stats = run(&app, NOW + 6 * MIN).await;
    assert_eq!(stats.still_offline, 1);
    run(&app, NOW + 56 * MIN).await;
    assert_eq!(app.mail.sent().len(), 2);

    // Back: one email each, and the record is gone.
    check_in(&app, "k1", NOW + 57 * MIN);
    let stats = run(&app, NOW + 60 * MIN).await;
    assert_eq!(stats.sent_back_online, 2);
    let sent = recipients(&app);
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[2].1, "Kiosk back online: Kiosk k1 at Unit A");
    assert_eq!(session(&app, "k1").offline_alert.alerted_last_contact, None);

    run(&app, NOW + 65 * MIN).await;
    assert_eq!(app.mail.sent().len(), 4);
}

#[tokio::test]
async fn a_kiosk_moved_to_prod_is_held_to_30_minutes() {
    let app = setup(NOW - 20 * MIN);
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("k1")
        .unwrap()
        .client_info = None;
    run(&app, NOW).await;
    assert!(app.mail.sent().is_empty());
    run(&app, NOW + 10 * MIN).await;
    assert_eq!(app.mail.sent().len(), 2);
}

#[tokio::test]
async fn a_recipient_who_lost_access_or_was_disabled_gets_nothing() {
    let app = setup(NOW - 20 * MIN);
    grant(&app, "viewer", &[], &[]);
    app.db
        .users
        .lock()
        .unwrap()
        .get_mut("admin")
        .unwrap()
        .enabled = false;
    seed_user(&app, "root", true);
    app.db
        .users
        .lock()
        .unwrap()
        .get_mut("root")
        .unwrap()
        .is_super = true;
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("k1")
        .unwrap()
        .offline_alert
        .user_ids
        .push("root".into());

    let stats = run(&app, NOW).await;
    assert_eq!(stats.skipped_recipients, 3);
    assert!(app.mail.sent().is_empty());
    // Still recorded: the outage was handled, with nobody left to tell.
    assert!(
        session(&app, "k1")
            .offline_alert
            .alerted_last_contact
            .is_some()
    );
}

#[tokio::test]
async fn kiosks_with_alerts_off_or_that_cannot_be_offline_are_left_alone() {
    let app = setup(NOW - 20 * MIN);
    kiosk(&app, "off", NOW - 86_400, "prod", false, &["admin"]);
    kiosk(&app, "gone", NOW - 86_400, "prod", true, &["admin"]);
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("gone")
        .unwrap()
        .active = false;
    kiosk(&app, "replaced", NOW - 86_400, "prod", true, &["admin"]);
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("replaced")
        .unwrap()
        .key_released_at = Some(1);
    app.db.sessions.lock().unwrap().remove("k1");

    run(&app, NOW).await;
    assert!(app.mail.sent().is_empty());
}

#[tokio::test]
async fn back_online_after_alerts_were_turned_off_is_forgotten_quietly() {
    let app = setup(NOW - 20 * MIN);
    run(&app, NOW).await;
    assert_eq!(app.mail.sent().len(), 2);
    app.db
        .sessions
        .lock()
        .unwrap()
        .get_mut("k1")
        .unwrap()
        .offline_alert
        .enabled = false;
    check_in(&app, "k1", NOW + MIN);

    let stats = run(&app, NOW + 5 * MIN).await;
    assert_eq!(stats.cleared_silently, 1);
    assert_eq!(app.mail.sent().len(), 2);
    assert_eq!(session(&app, "k1").offline_alert.alerted_last_contact, None);
}

/// A mail server that is down.
struct Down;

impl mail::Handler for Down {
    async fn send_plain_text(&self, _: EmailKind, _: &str, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("SES is down")
    }
    async fn send_multipart(
        &self,
        _: EmailKind,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> anyhow::Result<()> {
        anyhow::bail!("SES is down")
    }
}

#[tokio::test]
async fn an_alert_nobody_received_is_tried_again_next_run() {
    let app = setup(NOW - 20 * MIN);
    let stats = run_with(&app, &Down, NOW).await;
    assert_eq!(stats.send_failures, 2);
    assert_eq!(stats.failures(), 2);
    assert_eq!(session(&app, "k1").offline_alert.alerted_last_contact, None);

    let stats = run(&app, NOW + 5 * MIN).await;
    assert_eq!(stats.sent_offline, 2);
}

#[tokio::test]
async fn every_kiosk_quiet_at_once_emails_nobody() {
    let app = setup(NOW - 40 * MIN);
    for i in 2..=5 {
        check_in(&app, &format!("k{i}"), NOW - 35 * MIN);
    }
    let stats = run(&app, NOW).await;
    let quiet = stats.global_quiet.expect("everything is quiet");
    assert_eq!(quiet.newest_contact, NOW - 35 * MIN);
    assert_eq!(quiet.kiosks, 5);
    assert!(!quiet.already_alerted);
    assert!(app.mail.sent().is_empty());
    assert_eq!(session(&app, "k1").offline_alert.alerted_last_contact, None);

    // Once the alert is recorded, the same quiet spell doesn't raise it again.
    kiosk_offline::record_global_alert(&app.db, &quiet, NOW)
        .await
        .unwrap();
    let stats = run(&app, NOW + 5 * MIN).await;
    assert!(stats.global_quiet.unwrap().already_alerted);

    // One kiosk anywhere checking in ends it, and the real outage is emailed.
    check_in(&app, "k3", NOW + 9 * MIN);
    let stats = run(&app, NOW + 10 * MIN).await;
    assert_eq!(stats.global_quiet, None);
    assert_eq!(stats.sent_offline, 2);
}

#[tokio::test]
async fn a_dry_run_writes_nothing() {
    let app = setup(NOW - 20 * MIN);
    let stats = kiosk_offline::run(
        &app.db,
        &app.mail,
        &JobArgs {
            dry_run: true,
            ..args(NOW)
        },
    )
    .await
    .unwrap();
    assert_eq!(stats.offline, 1);
    assert!(app.mail.sent().is_empty());
    assert_eq!(session(&app, "k1").offline_alert.alerted_last_contact, None);
}
