//! [`FakeDb`]'s periods.

use seslogin::db;

use super::{FakeDb, unsupported};

/// Whether a period passes a category filter (`None` = no filter).
fn matches_categories(period: &db::Period, category_ids: Option<&[String]>) -> bool {
    category_ids.is_none_or(|ids| period.category_id.as_ref().is_some_and(|c| ids.contains(c)))
}

/// Order by start time as the real index does, apply the page's cursor and cut to the page
/// size. As in `dynamodb.rs`, `after` is the page following the cursor in the list's own
/// order, and `before` the page preceding it, still in the list's order.
fn sort_and_limit(periods: &mut Vec<db::Period>, page: &db::ListPeriodsPage) {
    periods.sort_by(|a, b| (a.start_time, &a.id).cmp(&(b.start_time, &b.id)));
    if page.descending {
        periods.reverse();
    }
    let limit = page.limit.max(0) as usize;
    let position = |p: &db::Period, c: &db::PeriodCursor| {
        let order = (p.start_time, p.id.as_str()).cmp(&(c.start_time, c.id.as_str()));
        if page.descending {
            order.reverse()
        } else {
            order
        }
    };
    if let Some(cursor) = &page.after {
        periods.retain(|p| position(p, cursor) == std::cmp::Ordering::Greater);
    } else if let Some(cursor) = &page.before {
        periods.retain(|p| position(p, cursor) == std::cmp::Ordering::Less);
        let excess = periods.len().saturating_sub(limit);
        periods.drain(..excess);
    }
    periods.truncate(limit);
}

impl db::PeriodStore for FakeDb {
    async fn list_periods_for_location(
        &self,
        location_id: &str,
        only_active: bool,
        timestamp_range: Option<(u64, u64)>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<db::Period>> {
        self.period_lists.lock().unwrap().push("location");
        let mut found: Vec<db::Period> = self
            .periods
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.location_id == location_id && p.deleted.is_none())
            .filter(|p| !only_active || p.end_time.is_none())
            .filter(|p| timestamp_range.is_none_or(|(lo, hi)| (lo..=hi).contains(&p.start_time)))
            .filter(|p| matches_categories(p, category_ids))
            .cloned()
            .collect();
        sort_and_limit(&mut found, &page);
        Ok(found)
    }
    async fn list_periods_for_person(
        &self,
        person_id: &str,
        location_id: Option<&str>,
        only_unfinished: Option<bool>,
        category_ids: Option<&[String]>,
        page: db::ListPeriodsPage,
    ) -> db::Result<Vec<db::Period>> {
        self.period_lists.lock().unwrap().push("person");
        let mut found: Vec<db::Period> = self
            .periods
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.person_id.as_deref() == Some(person_id) && p.deleted.is_none())
            .filter(|p| location_id.is_none_or(|l| p.location_id == l))
            .filter(|p| only_unfinished != Some(true) || p.end_time.is_none())
            .filter(|p| matches_categories(p, category_ids))
            .cloned()
            .collect();
        sort_and_limit(&mut found, &page);
        Ok(found)
    }
    async fn get_periods<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::Period>>> {
        let periods = self.periods.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| periods.get(id.as_ref()).cloned())
            .collect())
    }
    async fn end_period(
        &self,
        period: &db::Period,
        signed_out_session_id: Option<&str>,
    ) -> db::Result<db::Period> {
        let mut periods = self.periods.lock().unwrap();
        let period = periods
            .get_mut(&period.id)
            .ok_or_else(|| db::Error::NotFound(period.id.clone()))?;
        period.end_time = Some(seslogin::clock::now_sec());
        period.signed_out_session_id = signed_out_session_id.map(str::to_string);
        period.version += 1;
        Ok(period.clone())
    }
    async fn start_period_for_person_location(
        &self,
        person_id: &str,
        location_id: &str,
        signed_in_session_id: Option<&str>,
        start_time: Option<u64>,
    ) -> db::Result<db::Period> {
        let now = seslogin::clock::now_sec();
        let period = db::Period {
            id: seslogin::dynamodb::new_id(),
            person_id: Some(person_id.to_string()),
            guest_name: None,
            comment: None,
            location_id: location_id.to_string(),
            category_id: None,
            start_time: start_time.unwrap_or(now),
            end_time: None,
            signed_in_session_id: signed_in_session_id.map(str::to_string),
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(now),
            updated_at: Some(now),
        };
        self.periods
            .lock()
            .unwrap()
            .insert(period.id.clone(), period.clone());
        Ok(period)
    }
    async fn start_guest_period(
        &self,
        location_id: &str,
        guest_name: &str,
        comment: Option<&str>,
        signed_in_session_id: &str,
    ) -> db::Result<db::Period> {
        let now = seslogin::clock::now_sec();
        let period = db::Period {
            id: seslogin::dynamodb::new_id(),
            person_id: None,
            guest_name: Some(guest_name.to_string()),
            comment: comment.map(str::to_string),
            location_id: location_id.to_string(),
            category_id: None,
            start_time: now,
            end_time: None,
            signed_in_session_id: Some(signed_in_session_id.to_string()),
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(now),
            updated_at: Some(now),
        };
        self.periods
            .lock()
            .unwrap()
            .insert(period.id.clone(), period.clone());
        Ok(period)
    }
    async fn create_period(
        &self,
        person_id: &str,
        location_id: &str,
        category_id: &str,
        start_time: u64,
        end_time: u64,
        comment: Option<&str>,
    ) -> db::Result<db::Period> {
        let now = seslogin::clock::now_sec();
        let period = db::Period {
            id: seslogin::dynamodb::new_id(),
            person_id: Some(person_id.to_string()),
            guest_name: None,
            comment: comment.map(str::to_string),
            location_id: location_id.to_string(),
            category_id: Some(category_id.to_string()),
            start_time,
            end_time: Some(end_time),
            signed_in_session_id: None,
            signed_out_session_id: None,
            version: 1,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(now),
            updated_at: Some(now),
        };
        self.periods
            .lock()
            .unwrap()
            .insert(period.id.clone(), period.clone());
        Ok(period)
    }
    /// The shapes the admin edit pages use (member, member times/category, guest, delete),
    /// bumping `version` as the real implementation does.
    async fn update_period(&self, id: &str, change: db::PeriodUpdateShape<'_>) -> db::Result<u64> {
        let mut periods = self.periods.lock().unwrap();
        let period = periods
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        let apply_comment = |period: &mut db::Period, comment: Option<Option<&str>>| {
            if let Some(comment) = comment {
                period.comment = comment.map(str::to_string);
            }
        };
        match change {
            db::PeriodUpdateShape::TimeCategory {
                start_time,
                end_time,
                category_id,
                comment,
                expected_version,
                ..
            } => {
                if let Some(expected) = expected_version
                    && (period.version != expected || period.end_time.is_some())
                {
                    return Err(db::Error::Conflict(id.to_string()));
                }
                period.start_time = start_time as u64;
                period.end_time = Some(end_time as u64);
                period.category_id = Some(category_id.to_string());
                apply_comment(period, comment);
            }
            db::PeriodUpdateShape::Guest {
                guest_name,
                start_time,
                end_time,
                comment,
            } => {
                period.guest_name = Some(guest_name.to_string());
                period.start_time = start_time as u64;
                period.end_time = Some(end_time as u64);
                apply_comment(period, comment);
            }
            db::PeriodUpdateShape::AutoClose {
                end_time,
                comment,
                expected_version,
            } => {
                if period.version != expected_version || period.end_time.is_some() {
                    return Err(db::Error::Conflict(id.to_string()));
                }
                period.end_time = Some(end_time);
                period.comment = Some(comment.to_string());
            }
            db::PeriodUpdateShape::Delete => {
                period.deleted = Some(seslogin::clock::now_sec());
            }
            db::PeriodUpdateShape::Fields {
                person_id,
                location_id,
                category_id,
                start_time,
                end_time,
                comment,
            } => {
                period.person_id = Some(person_id.to_string());
                period.location_id = location_id.to_string();
                period.category_id = Some(category_id.to_string());
                period.start_time = start_time as u64;
                period.end_time = Some(end_time as u64);
                apply_comment(period, comment);
            }
        }
        period.version += 1;
        Ok(period.version)
    }
    async fn list_open_periods(&self) -> db::Result<Vec<db::Result<db::Period>>> {
        Ok(self
            .periods
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.end_time.is_none() && p.deleted.is_none())
            .cloned()
            .map(Ok)
            .collect())
    }
    async fn scan_periods(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<db::Period>> {
        unsupported()
    }
    async fn bump_period_version(&self, _period_id: &str) -> db::Result<u64> {
        unsupported()
    }
}
