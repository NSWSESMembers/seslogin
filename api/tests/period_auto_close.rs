//! `period_auto_close::run` end to end against the shared in-memory `FakeDb`, wrapped in an
//! `AuditingHandler` the way the checker runs it.

mod common;

use common::FakeDb;
use seslogin::audit::{self, AuditContext, AuditingHandler};
use seslogin::db::{self, AuditAction, AuditEntityType, PeriodStore as _, PeriodUpdateShape};
use seslogin::metrics::events::{Attendance, Event, Kind, Method, capture};
use seslogin::period_auto_close::{self, COMMENT, MAX_OPEN_S, MAX_PER_RUN};

const NOW: u64 = 1_800_000_000;

fn period(id: &str, start_time: u64) -> db::Period {
    db::Period {
        id: id.to_string(),
        person_id: Some("alice".to_string()),
        guest_name: None,
        comment: None,
        location_id: "loc-a".to_string(),
        category_id: None,
        start_time,
        end_time: None,
        signed_in_session_id: Some("kiosk-1".to_string()),
        signed_out_session_id: None,
        version: 1,
        nitc_event_id: None,
        nitc_participant_id: None,
        nitc_exported_version: None,
        deleted: None,
        created_at: Some(start_time),
        updated_at: Some(start_time),
    }
}

fn db_with(periods: impl IntoIterator<Item = db::Period>) -> AuditingHandler<FakeDb> {
    let fake = FakeDb::default();
    fake.periods
        .lock()
        .unwrap()
        .extend(periods.into_iter().map(|p| (p.id.clone(), p)));
    AuditingHandler::new(fake)
}

fn fixture() -> AuditingHandler<FakeDb> {
    db_with([
        period("ancient", 1_400_000_000),
        period("just-due", NOW - MAX_OPEN_S),
        period("not-quite", NOW - MAX_OPEN_S + 1),
        db::Period {
            person_id: None,
            guest_name: Some("Visitor".to_string()),
            comment: Some("Delivering sandbags".to_string()),
            ..period("guest", NOW - MAX_OPEN_S - 10)
        },
        db::Period {
            end_time: Some(1_400_000_500),
            ..period("closed", 1_400_000_000)
        },
        db::Period {
            deleted: Some(1_400_000_500),
            ..period("deleted", 1_400_000_000)
        },
    ])
}

fn get(db: &AuditingHandler<FakeDb>, id: &str) -> db::Period {
    db.inner().periods.lock().unwrap()[id].clone()
}

const DUE: [&str; 3] = ["ancient", "guest", "just-due"];

fn due_ids(summary: &period_auto_close::Summary) -> Vec<&str> {
    summary.due.iter().map(|p| p.id.as_str()).collect()
}

#[tokio::test]
async fn a_dry_run_finds_them_but_changes_nothing() {
    let db = fixture();
    let (summary, events) = capture(period_auto_close::run(&db, NOW, true)).await;
    let summary = summary.unwrap();
    assert_eq!(due_ids(&summary), DUE);
    assert_eq!((summary.open, summary.closed), (4, 0));
    for id in DUE {
        assert_eq!(get(&db, id).end_time, None, "{id} should be untouched");
    }
    assert!(events.is_empty());
    assert!(db.inner().audit_entries().is_empty());
}

#[tokio::test]
async fn forgotten_periods_are_closed_an_hour_after_they_started() {
    let db = fixture();
    let before = get(&db, "closed");
    let (summary, events) = capture(audit::scope(
        AuditContext::system("period-auto-close"),
        period_auto_close::run(&db, NOW, false),
    ))
    .await;
    let summary = summary.unwrap();
    assert_eq!(due_ids(&summary), DUE);
    assert_eq!((summary.closed, summary.failed), (3, 0));

    for id in DUE {
        let p = get(&db, id);
        assert_eq!(p.end_time, Some(p.start_time + 3600), "{id}");
        assert_eq!((p.category_id, p.signed_out_session_id), (None, None));
    }
    assert_eq!(get(&db, "ancient").comment.as_deref(), Some(COMMENT));
    assert_eq!(
        get(&db, "guest").comment.unwrap(),
        format!("Delivering sandbags ({COMMENT})")
    );
    assert_eq!(get(&db, "not-quite").end_time, None);
    assert_eq!(get(&db, "closed"), before);
    assert_eq!(get(&db, "deleted").end_time, None);

    let sign_out = |kind| {
        Event::SignOut(Attendance {
            location_id: "loc-a".into(),
            method: Method::Auto,
            kind,
            person_id: None,
        })
    };
    assert_eq!(
        events,
        [Kind::Member, Kind::Guest, Kind::Member].map(sign_out)
    );

    let entries = db.inner().audit_entries();
    assert_eq!(entries.len(), 3);
    for entry in &entries {
        assert_eq!(entry.entity_type, AuditEntityType::Period);
        assert_eq!(entry.action, AuditAction::Update);
        assert_eq!(entry.actor_id.as_deref(), Some("period-auto-close"));
        assert_eq!(entry.location_ids, ["loc-a"]);
        let mut fields: Vec<_> = entry.changes.iter().map(|c| c.field.as_str()).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["comment", "end_time"]);
    }

    // A second run finds nothing left to do.
    let again = period_auto_close::run(&db, NOW, false).await.unwrap();
    assert!(again.due.is_empty());
}

#[tokio::test]
async fn a_period_that_changed_since_it_was_read_is_left_alone() {
    let db = fixture();
    let read = get(&db, "ancient");
    // Someone signs them out in between.
    let signed_out = db.end_period(&read, None).await.unwrap();
    let result = db
        .update_period(
            "ancient",
            PeriodUpdateShape::AutoClose {
                end_time: read.start_time + 3600,
                comment: COMMENT,
                expected_version: read.version,
            },
        )
        .await;
    assert!(matches!(result, Err(db::Error::Conflict(_))), "{result:?}");
    assert_eq!(get(&db, "ancient"), signed_out);
}

#[tokio::test]
async fn too_many_at_once_closes_none() {
    let many = |n: usize| db_with((0..n).map(|i| period(&format!("p{i}"), 1_400_000_000)));

    let db = many(MAX_PER_RUN + 1);
    let summary = period_auto_close::run(&db, NOW, false).await.unwrap();
    assert!(summary.refused);
    assert_eq!((summary.due.len(), summary.closed), (MAX_PER_RUN + 1, 0));
    assert_eq!(get(&db, "p0").end_time, None);

    let db = many(MAX_PER_RUN);
    let summary = period_auto_close::run(&db, NOW, false).await.unwrap();
    assert!(!summary.refused);
    assert_eq!(summary.closed, MAX_PER_RUN);
}
