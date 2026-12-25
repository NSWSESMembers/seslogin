//! Auditing for periods: what a write's diff shows, and [`db::PeriodStore`] for
//! [`AuditingHandler`].

use serde_json::json;

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, Period};

use super::{AuditingHandler, Fields, Recorded, creation, diff, num, opt_num, opt_text, text};

pub(super) fn period_fields(p: &Period) -> Fields {
    Fields::default()
        .with("person_id", opt_text(p.person_id.as_deref()))
        .with("guest_name", opt_text(p.guest_name.as_deref()))
        .with("comment", opt_text(p.comment.as_deref()))
        .with("location_id", text(&p.location_id))
        .with("category_id", opt_text(p.category_id.as_deref()))
        .with("start_time", num(p.start_time))
        .with("end_time", opt_num(p.end_time))
        .with(
            "signed_in_session_id",
            opt_text(p.signed_in_session_id.as_deref()),
        )
        .with(
            "signed_out_session_id",
            opt_text(p.signed_out_session_id.as_deref()),
        )
        .with("deleted", opt_num(p.deleted))
}

pub(super) fn period_create_changes(p: &Period) -> Vec<AuditFieldChange> {
    creation(&period_fields(p))
}

/// The changes `end_period` made, from the period it was given and the one it returned.
pub(super) fn period_end_changes(before: &Period, after: &Period) -> Vec<AuditFieldChange> {
    diff(&period_fields(before), &period_fields(after))
}

pub(super) fn apply_comment(after: &mut Fields, comment: &Option<Option<&str>>) {
    // `None` leaves the comment alone, `Some(None)` clears it, `Some(Some(_))` sets it.
    if let Some(comment) = comment {
        after.set("comment", opt_text(*comment));
    }
}

/// The action and field changes of an `update_period`. Times arrive signed; the stored
/// value is a non-negative number of seconds, so they are recorded as numbers as given.
pub(super) fn period_update_changes(
    before: Option<&Period>,
    shape: &db::PeriodUpdateShape<'_>,
    now: u64,
) -> (AuditAction, Vec<AuditFieldChange>) {
    let before = before.map(period_fields).unwrap_or_default();
    let mut after = before.clone();
    let mut action = AuditAction::Update;
    match shape {
        db::PeriodUpdateShape::Fields {
            person_id,
            location_id,
            category_id,
            start_time,
            end_time,
            comment,
        } => {
            after.set("person_id", text(person_id));
            after.set("location_id", text(location_id));
            after.set("category_id", text(category_id));
            after.set("start_time", Some(json!(start_time)));
            after.set("end_time", Some(json!(end_time)));
            apply_comment(&mut after, comment);
        }
        db::PeriodUpdateShape::TimeCategory {
            start_time,
            end_time,
            category_id,
            signed_out_session_id,
            comment,
            ..
        } => {
            after.set("start_time", Some(json!(start_time)));
            after.set("end_time", Some(json!(end_time)));
            after.set("category_id", text(category_id));
            if let Some(session) = signed_out_session_id {
                after.set("signed_out_session_id", text(session));
            }
            apply_comment(&mut after, comment);
        }
        db::PeriodUpdateShape::Guest {
            guest_name,
            start_time,
            end_time,
            comment,
        } => {
            after.set("guest_name", text(guest_name));
            after.set("start_time", Some(json!(start_time)));
            after.set("end_time", Some(json!(end_time)));
            apply_comment(&mut after, comment);
        }
        db::PeriodUpdateShape::AutoClose {
            end_time, comment, ..
        } => {
            after.set("end_time", num(*end_time));
            after.set("comment", text(comment));
        }
        db::PeriodUpdateShape::Delete => {
            action = AuditAction::Delete;
            after.set("deleted", num(now));
        }
    }
    (action, diff(&before, &after))
}

/// The locations a period update affects: the period's current one, plus the new one when
/// the update moves it.
pub(super) fn period_update_locations(
    before: Option<&Period>,
    shape: &db::PeriodUpdateShape<'_>,
) -> Vec<String> {
    let mut locations: Vec<String> = before.map(|p| p.location_id.clone()).into_iter().collect();
    if let db::PeriodUpdateShape::Fields { location_id, .. } = shape {
        locations.push(location_id.to_string());
    }
    locations
}

impl<D: db::Handler> db::PeriodStore for AuditingHandler<D> {
    async fn create_period(
        &self,
        person_id: &str,
        location_id: &str,
        category_id: &str,
        start_time: u64,
        end_time: u64,
        comment: Option<&str>,
    ) -> db::Result<Period> {
        let period = self
            .inner
            .create_period(
                person_id,
                location_id,
                category_id,
                start_time,
                end_time,
                comment,
            )
            .await?;
        self.record_period_create(&period).await;
        Ok(period)
    }
    async fn start_period_for_person_location(
        &self,
        person_id: &str,
        location_id: &str,
        signed_in_session_id: Option<&str>,
        start_time: Option<u64>,
    ) -> db::Result<Period> {
        let period = self
            .inner
            .start_period_for_person_location(
                person_id,
                location_id,
                signed_in_session_id,
                start_time,
            )
            .await?;
        self.record_period_create(&period).await;
        Ok(period)
    }
    async fn start_guest_period(
        &self,
        location_id: &str,
        guest_name: &str,
        comment: Option<&str>,
        signed_in_session_id: &str,
    ) -> db::Result<Period> {
        let period = self
            .inner
            .start_guest_period(location_id, guest_name, comment, signed_in_session_id)
            .await?;
        self.record_period_create(&period).await;
        Ok(period)
    }
    async fn end_period(
        &self,
        period: &Period,
        signed_out_session_id: Option<&str>,
    ) -> db::Result<Period> {
        let ended = self.inner.end_period(period, signed_out_session_id).await?;
        let label = self
            .period_label(ended.person_id.as_deref(), ended.guest_name.as_deref())
            .await;
        self.record(Recorded {
            entity_type: AuditEntityType::Period,
            entity_id: &ended.id,
            action: AuditAction::Update,
            label,
            location_ids: vec![ended.location_id.clone()],
            changes: period_end_changes(period, &ended),
        })
        .await;
        Ok(ended)
    }
    async fn update_period(&self, id: &str, change: db::PeriodUpdateShape<'_>) -> db::Result<u64> {
        let before = self.before_period(id).await;
        let (action, changes) =
            period_update_changes(before.as_ref(), &change, crate::clock::now_sec());
        let location_ids = period_update_locations(before.as_ref(), &change);
        // Name the period after whoever it belongs to once the write has landed.
        let person_id = match &change {
            db::PeriodUpdateShape::Fields { person_id, .. } => Some(person_id.to_string()),
            _ => before.as_ref().and_then(|p| p.person_id.clone()),
        };
        let guest_name = match &change {
            db::PeriodUpdateShape::Guest { guest_name, .. } => Some(guest_name.to_string()),
            _ => before.as_ref().and_then(|p| p.guest_name.clone()),
        };
        let version = self.inner.update_period(id, change).await?;
        let label = self
            .period_label(person_id.as_deref(), guest_name.as_deref())
            .await;
        self.record(Recorded {
            entity_type: AuditEntityType::Period,
            entity_id: id,
            action,
            label,
            location_ids,
            changes,
        })
        .await;
        Ok(version)
    }
    async fn list_periods_for_location(
        &self,
        location_id: &str,
        only_active: bool,
        timestamp_range: Option<(u64, u64)>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        self.inner
            .list_periods_for_location(
                location_id,
                only_active,
                timestamp_range,
                category_ids,
                page,
            )
            .await
    }
    async fn list_periods_for_person(
        &self,
        person_id: &str,
        location_id: Option<&str>,
        only_unfinished: Option<bool>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<Period>> {
        self.inner
            .list_periods_for_person(person_id, location_id, only_unfinished, category_ids, page)
            .await
    }
    async fn get_periods<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Period>>> {
        self.inner.get_periods(ids).await
    }
    async fn list_open_periods(&self) -> db::Result<Vec<db::Result<Period>>> {
        self.inner.list_open_periods().await
    }
    async fn scan_periods(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Period>> {
        self.inner.scan_periods(cursor, limit).await
    }
    async fn bump_period_version(&self, period_id: &str) -> db::Result<u64> {
        self.inner.bump_period_version(period_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;
    use serde_json::json;

    #[test]
    fn period_create_includes_the_person_and_omits_bookkeeping() {
        let changes = period_create_changes(&period());
        assert_eq!(
            fields(&changes),
            vec![
                "person_id",
                "location_id",
                "category_id",
                "start_time",
                "end_time"
            ]
        );
        assert_eq!(change(&changes, "person_id").after, Some(json!("p1")));
        assert!(!fields(&changes).contains(&"version"));
        assert!(!fields(&changes).contains(&"updated_at"));
    }

    #[test]
    fn ending_a_period_diffs_the_returned_period() {
        let mut open = period();
        open.end_time = None;
        let mut ended = open.clone();
        ended.end_time = Some(5000);
        ended.signed_out_session_id = Some("s1".into());
        ended.version = 4;
        let changes = period_end_changes(&open, &ended);
        assert_eq!(fields(&changes), vec!["end_time", "signed_out_session_id"]);
    }

    #[test]
    fn period_time_category_update_and_three_state_comment() {
        let mut p = period();
        p.comment = Some("late".into());
        let shape = |comment| db::PeriodUpdateShape::TimeCategory {
            start_time: 1000,
            end_time: 2500,
            category_id: "cat1",
            signed_out_session_id: None,
            comment,
            expected_version: None,
        };

        // `None` leaves the comment alone.
        let (_, changes) = period_update_changes(Some(&p), &shape(None), 9);
        assert_eq!(fields(&changes), vec!["end_time"]);
        assert_eq!(change(&changes, "end_time").before, Some(json!(2000)));
        assert_eq!(change(&changes, "end_time").after, Some(json!(2500)));

        // `Some(None)` clears it.
        let (_, changes) = period_update_changes(Some(&p), &shape(Some(None)), 9);
        assert_eq!(change(&changes, "comment").before, Some(json!("late")));
        assert_eq!(change(&changes, "comment").after, None);

        // `Some(Some(_))` sets it.
        let (_, changes) = period_update_changes(Some(&p), &shape(Some(Some("on time"))), 9);
        assert_eq!(change(&changes, "comment").after, Some(json!("on time")));
    }

    #[test]
    fn period_fields_update_that_moves_it_affects_both_locations() {
        let shape = db::PeriodUpdateShape::Fields {
            person_id: "p1",
            location_id: "loc-b",
            category_id: "cat1",
            start_time: 1000,
            end_time: 2000,
            comment: None,
        };
        let (action, changes) = period_update_changes(Some(&period()), &shape, 9);
        assert_eq!(action, AuditAction::Update);
        assert_eq!(fields(&changes), vec!["location_id"]);
        assert_eq!(
            period_update_locations(Some(&period()), &shape),
            vec!["loc-a".to_string(), "loc-b".to_string()]
        );
    }

    #[test]
    fn period_guest_edit_and_delete() {
        let mut guest = period();
        guest.person_id = None;
        guest.category_id = None;
        guest.guest_name = Some("Visitor".into());
        let (_, changes) = period_update_changes(
            Some(&guest),
            &db::PeriodUpdateShape::Guest {
                guest_name: "Visitor Two",
                start_time: 1000,
                end_time: 2000,
                comment: None,
            },
            9,
        );
        assert_eq!(fields(&changes), vec!["guest_name"]);

        let (action, changes) =
            period_update_changes(Some(&period()), &db::PeriodUpdateShape::Delete, 77);
        assert_eq!(action, AuditAction::Delete);
        assert_eq!(change(&changes, "deleted").after, Some(json!(77)));
    }
}
