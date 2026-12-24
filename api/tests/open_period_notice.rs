//! The automated "forgot to sign out" email: who is mailed, when, and what stops it.
//!
//! Uses the shared `FakeDb` (`tests/common/mod.rs`) and the recording `mockmail`. Every
//! run is at a fixed `now`, so the waves are exercised without waiting for them.

mod common;

use common::{FakeDb, fake_app, seed_location, seed_person};
use seslogin::mail::EmailKind;
use seslogin::open_period_notice::{self, NoticeArgs, NoticeScope, NoticeStats};
use seslogin::{db, mail, member_settings, mockmail, mockqueue, mockrealtime, period_link};

type App =
    seslogin::app::MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

const H: u64 = 3600;
/// 12:00 on Friday 24 July 2026 in Sydney.
const NOON: u64 = 1_784_858_400;

/// Unit A has reminders on and Unit B doesn't. Alice, a member of Unit B, and Bob, of
/// Unit A, both have an email.
fn setup() -> App {
    let app = fake_app();
    seed_location(&app, "loc-a", "Unit A");
    seed_location(&app, "loc-b", "Unit B");
    location(&app, "loc-a", |l| l.sign_out_reminders_enabled = true);
    seed_person(&app, "alice", "loc-b", "Alice", "Anderson", "1001", None);
    seed_person(&app, "bob", "loc-a", "Bob", "Brown", "1002", None);
    for id in ["alice", "bob"] {
        person(&app, id, |p| p.email = Some(format!("{id}@seslogin.test")));
    }
    app
}

fn location(app: &App, id: &str, change: impl FnOnce(&mut db::Location)) {
    change(app.db.locations.lock().unwrap().get_mut(id).unwrap());
}

fn person(app: &App, id: &str, change: impl FnOnce(&mut db::Person)) {
    change(app.db.persons.lock().unwrap().get_mut(id).unwrap());
}

/// An open entry for `person_id` at `location_id`, started `age` before [`NOON`].
fn sign_in(app: &App, id: &str, person_id: Option<&str>, location_id: &str, age: u64) {
    app.db.periods.lock().unwrap().insert(
        id.to_string(),
        db::Period {
            id: id.to_string(),
            person_id: person_id.map(str::to_string),
            guest_name: None,
            comment: None,
            location_id: location_id.to_string(),
            category_id: None,
            start_time: NOON - age,
            end_time: None,
            signed_in_session_id: None,
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(1),
            updated_at: Some(1),
        },
    );
}

fn args(now: u64) -> NoticeArgs {
    NoticeArgs {
        scope: NoticeScope::TurnedOn,
        person_id_filter: None,
        max_per_run: 200,
        max_candidates: 2000,
        dry_run: false,
        now,
        override_to: None,
    }
}

async fn run(app: &App, args: NoticeArgs) -> NoticeStats {
    open_period_notice::run(&app.db, &app.mail, &args)
        .await
        .unwrap()
}

fn recipients(app: &App) -> Vec<String> {
    app.mail.sent().into_iter().map(|m| m.to).collect()
}

#[tokio::test]
async fn only_entries_at_a_unit_with_reminders_on_are_mailed() {
    let app = setup();
    // Alice is a visitor at Unit A: what counts is where she is signed in.
    sign_in(&app, "at-a", Some("alice"), "loc-a", 13 * H);
    sign_in(&app, "at-b", Some("bob"), "loc-b", 13 * H);

    let stats = run(&app, args(NOON)).await;

    assert_eq!(stats.sent_wave, [1, 0, 0]);
    assert_eq!(stats.locations_queried, 1);
    let sent = app.mail.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].to, "alice@seslogin.test");
    assert_eq!(sent[0].subject, "Forgot to sign out at SES?");
    assert!(sent[0].body.contains("recorded for you at Unit A"));
    assert!(sent[0].body.contains("/period#slp_"));
    // And the link to her own settings, to turn these off.
    let token = sent[0]
        .body
        .split("/member/settings#token=")
        .nth(1)
        .and_then(|rest| rest.split('&').next())
        .expect("a settings link");
    let owner = member_settings::resolve_token(&app.db, token)
        .await
        .unwrap();
    assert_eq!(owner.id, "alice");
}

#[tokio::test]
async fn a_disabled_unit_is_left_alone() {
    let app = setup();
    location(&app, "loc-a", |l| l.enabled = false);
    sign_in(&app, "p", Some("bob"), "loc-a", 13 * H);

    assert_eq!(run(&app, args(NOON)).await, NoticeStats::default());
    assert!(app.mail.sent().is_empty());
}

#[tokio::test]
async fn people_who_cannot_or_do_not_want_to_be_mailed_are_skipped() {
    let app = setup();
    seed_person(&app, "carol", "loc-a", "Carol", "Clark", "1003", None);
    seed_person(&app, "dan", "loc-a", "Dan", "Day", "1004", None);
    person(&app, "alice", |p| p.signed_in_reminders_off_at = Some(1));
    person(&app, "bob", |p| p.deleted = Some(1));
    person(&app, "carol", |p| p.email = Some("  ".to_string()));
    sign_in(&app, "opted-out", Some("alice"), "loc-a", 13 * H);
    sign_in(&app, "deleted", Some("bob"), "loc-a", 13 * H);
    sign_in(&app, "blank-email", Some("carol"), "loc-a", 13 * H);
    sign_in(&app, "no-email", Some("dan"), "loc-a", 13 * H);
    sign_in(&app, "guest", None, "loc-a", 13 * H);

    let stats = run(&app, args(NOON)).await;

    assert!(app.mail.sent().is_empty());
    assert_eq!(stats.skipped_opted_out, 1);
    assert_eq!(stats.skipped_deleted, 1);
    assert_eq!(stats.skipped_no_email, 2);
    assert_eq!(stats.skipped_guest, 1);
}

#[tokio::test]
async fn an_entry_gets_three_emails_and_no_more() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 12 * H);

    // Every hour for a week, as the schedule would (the quiet hours do nothing).
    let mut sent_at = Vec::new();
    for hour in 0..7 * 24 {
        if run(&app, args(NOON + hour * H)).await.sent_total() > 0 {
            sent_at.push(12 + hour);
        }
    }
    // Due at 12h, 24h and 48h. The last two fall at midnight, so they wait for 07:00.
    assert_eq!(sent_at, [12, 31, 55]);
    assert_eq!(app.mail.sent().len(), 3);
}

#[tokio::test]
async fn signing_out_stops_the_emails() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 12 * H);
    run(&app, args(NOON)).await;
    assert_eq!(app.mail.sent().len(), 1);

    app.db
        .periods
        .lock()
        .unwrap()
        .get_mut("p")
        .unwrap()
        .end_time = Some(NOON + H);
    run(&app, args(NOON + 24 * H)).await;
    assert_eq!(app.mail.sent().len(), 1);
}

#[tokio::test]
async fn several_open_entries_are_one_email_about_the_oldest() {
    let app = setup();
    sign_in(&app, "newer", Some("bob"), "loc-a", 13 * H);
    sign_in(&app, "older", Some("bob"), "loc-a", 15 * H);

    run(&app, args(NOON)).await;
    run(&app, args(NOON + H)).await;

    assert_eq!(recipients(&app), ["bob@seslogin.test"]);
    let count = async |id| {
        period_link::notice_period_sent_count(&app.db, id)
            .await
            .unwrap()
    };
    assert_eq!(count("older").await, 1);
    assert_eq!(count("newer").await, 0);
}

#[tokio::test]
async fn an_admins_remind_holds_the_next_email_off_for_twelve_hours() {
    let app = setup();
    sign_in(&app, "older", Some("bob"), "loc-a", 15 * H);
    sign_in(&app, "newer", Some("bob"), "loc-a", 13 * H);
    // Remind was pressed on the newer entry, not the one the job would pick.
    period_link::record_reminder_sent(&app.db, "newer", NOON - 2 * H)
        .await
        .unwrap();

    let stats = run(&app, args(NOON)).await;
    assert_eq!((stats.sent_total(), stats.skipped_gap), (0, 1));

    // 08:00 the next day, 22 hours after the press.
    let stats = run(&app, args(NOON + 20 * H)).await;
    assert_eq!(stats.sent_total(), 1);
}

#[tokio::test]
async fn nothing_is_sent_at_night() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 12 * H);
    assert_eq!(
        run(&app, args(NOON + 10 * H)).await,
        NoticeStats::default(),
        "22:00"
    );
    assert!(app.mail.sent().is_empty());
}

#[tokio::test]
async fn turning_reminders_on_does_not_mail_the_backlog() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 3 * 24 * H);
    let stats = run(&app, args(NOON)).await;
    assert_eq!((stats.sent_total(), stats.skipped_too_old_to_enter), (0, 1));
}

#[tokio::test]
async fn over_the_limit_nothing_is_sent_and_over_the_cap_the_rest_wait() {
    let app = setup();
    sign_in(&app, "bobs", Some("bob"), "loc-a", 13 * H);
    sign_in(&app, "alices", Some("alice"), "loc-a", 14 * H);

    let mut over_limit = args(NOON);
    over_limit.max_candidates = 1;
    let stats = run(&app, over_limit).await;
    assert!(stats.refused);
    assert!(app.mail.sent().is_empty());

    let mut capped = args(NOON);
    capped.max_per_run = 1;
    let stats = run(&app, capped).await;
    assert_eq!((stats.sent_total(), stats.truncated), (1, 1));
    assert_eq!(recipients(&app), ["alice@seslogin.test"], "oldest first");

    run(&app, args(NOON + H)).await;
    assert_eq!(recipients(&app).len(), 2);
}

#[tokio::test]
async fn a_dry_run_sends_and_records_nothing() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 13 * H);
    let mut dry = args(NOON);
    dry.dry_run = true;
    assert_eq!(run(&app, dry).await.sent_total(), 1);
    assert!(app.mail.sent().is_empty());
    assert!(app.db.ephemeral_state.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_unit_without_reminders_on_can_be_previewed_but_not_mailed() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-b", 13 * H);
    for scope in [
        NoticeScope::Preview(vec!["loc-b".to_string()]),
        NoticeScope::PreviewAll,
    ] {
        let mut preview = args(NOON);
        preview.scope = scope;
        assert!(
            open_period_notice::run(&app.db, &app.mail, &preview)
                .await
                .is_err()
        );
        preview.dry_run = true;
        assert_eq!(run(&app, preview).await.sent_total(), 1);
    }
    assert!(app.mail.sent().is_empty());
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
async fn a_failed_send_is_retried_after_the_gap_as_the_same_wave() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 12 * H);

    let stats = open_period_notice::run(&app.db, &Down, &args(NOON))
        .await
        .unwrap();
    assert_eq!((stats.sent_total(), stats.send_failures), (0, 1));
    assert_eq!(stats.failures(), 1);

    // Not straight away...
    let stats = run(&app, args(NOON + H)).await;
    assert_eq!((stats.sent_total(), stats.skipped_gap), (0, 1));
    // ...but the next morning, and still as the first email.
    let stats = run(&app, args(NOON + 20 * H)).await;
    assert_eq!(stats.sent_wave, [1, 0, 0]);
}

#[tokio::test]
async fn a_corrupt_marker_blocks_the_email() {
    let app = setup();
    sign_in(&app, "p", Some("bob"), "loc-a", 12 * H);
    for (id, kind) in [
        ("open_period_notice_person_bob", "open_period_notice_person"),
        ("open_period_notice_period_p", "open_period_notice"),
    ] {
        db::EphemeralStateStore::put_ephemeral_state(&app.db, id, kind, "not json", NOON * 2)
            .await
            .unwrap();
        assert_eq!(run(&app, args(NOON)).await.sent_total(), 0, "{id}");
        app.db.ephemeral_state.lock().unwrap().clear();
    }
    assert_eq!(run(&app, args(NOON)).await.sent_total(), 1);
}
