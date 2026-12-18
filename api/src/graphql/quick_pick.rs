//! Recently used categories, and the sign-out screen shortcuts made from them.

use super::categories::Category;
use super::dataloader::DatabaseLoader;
use super::people::Person;
use super::{CategoryId, PersonId};
use crate::app::App;
use crate::app::HasDb;
use crate::db;
use crate::db::{CategoryStore, PeriodStore};
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use async_graphql::SimpleObject;
use async_graphql::dataloader::DataLoader;
use std::collections::{HashMap, HashSet};
use tracing::warn;

/// A category recently used at a location, ranked by frequency, along with the
/// people who most recently picked it — powers the kiosk sign-out quick-pick.
pub struct LocationRecentCategory<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    agg: RecentCategoryAgg,
}

impl<A: App + HasDb + Send + Sync> LocationRecentCategory<A> {
    fn new(agg: RecentCategoryAgg) -> Self {
        Self {
            _marker: Default::default(),
            agg,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> LocationRecentCategory<A> {
    async fn category(&self, ctx: &Context<'_>) -> Result<Category<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(CategoryId(ID(self.agg.category_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Category with ID {} missing", self.agg.category_id))
    }

    async fn period_count(&self) -> i64 {
        self.agg.period_count
    }

    async fn last_used_at(&self) -> i64 {
        self.agg.last_used_at as i64
    }

    /// Up to 3 people who most recently used this category at this location,
    /// most-recent first.
    async fn recent_people(&self, ctx: &Context<'_>) -> Result<Vec<Person<A>>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        let loaded = loader
            .load_many(
                self.agg
                    .recent_person_ids
                    .iter()
                    .map(|id| PersonId(ID(id.clone())))
                    .collect::<Vec<PersonId>>(),
            )
            .await
            .map_err(|e| anyhow!("Failed to load people via DataLoader: {}", e))?;
        self.agg
            .recent_person_ids
            .iter()
            .map(|id| {
                loaded
                    .get(&PersonId(ID(id.clone())))
                    .cloned()
                    .flatten()
                    .ok_or_else(|| anyhow!("Person with ID {} missing", id))
            })
            .collect()
    }
}

/// A category recently used by a person, ranked by frequency — powers the kiosk
/// sign-out quick-pick.
pub struct PersonRecentCategory<A: App + HasDb + 'static> {
    _marker: std::marker::PhantomData<A>,
    agg: RecentCategoryAgg,
}

impl<A: App + HasDb + Send + Sync> PersonRecentCategory<A> {
    fn new(agg: RecentCategoryAgg) -> Self {
        Self {
            _marker: Default::default(),
            agg,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> PersonRecentCategory<A> {
    async fn category(&self, ctx: &Context<'_>) -> Result<Category<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(CategoryId(ID(self.agg.category_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Category with ID {} missing", self.agg.category_id))
    }

    async fn period_count(&self) -> i64 {
        self.agg.period_count
    }

    async fn last_used_at(&self) -> i64 {
        self.agg.last_used_at as i64
    }
}

// How many of the most recent periods to pull (via the cheap start_time-sorted
// GSIs) as the candidate pool for the kiosk "recent categories" quick-pick.
const RECENT_CATEGORIES_LOCATION_SCAN_LIMIT: i32 = 100;

const RECENT_CATEGORIES_PERSON_SCAN_LIMIT: i32 = 20;

// How many shortcuts each half of the quick-pick offers, and how many names are
// listed under a location shortcut.
const RECENT_CATEGORIES_LIMIT: usize = 6;

const RECENT_CATEGORIES_PEOPLE_CAP: usize = 3;

#[derive(Debug, Clone, PartialEq)]
struct RecentCategoryAgg {
    category_id: String,
    period_count: i64,
    last_used_at: u64,
    recent_person_ids: Vec<String>,
}

/// Rank categories by how often they appear in `periods`, tie-broken by recency.
///
/// `periods` MUST already be sorted newest-first (descending by `start_time`) — that
/// ordering is what lets a single pass both capture the true `last_used_at` for each
/// category (the first period seen for it) and collect up to `people_cap` of the most
/// recently *distinct* people who used it, without a second sort. Periods whose
/// category isn't in `enabled_category_ids` (deleted/never-created/disabled) are
/// skipped so a retired category is never suggested as a shortcut. Guest periods
/// (no `person_id`) are skipped outright — they carry no category either, so they
/// have nothing to contribute to the ranking.
fn rank_recent_categories<'a>(
    periods: impl Iterator<Item = &'a db::Period>,
    enabled_category_ids: &HashSet<String>,
    limit: usize,
    people_cap: usize,
) -> Vec<RecentCategoryAgg> {
    let mut by_category: HashMap<String, RecentCategoryAgg> = HashMap::new();

    for period in periods {
        let (Some(person_id), Some(category_id)) =
            (period.person_id.as_ref(), period.category_id.as_ref())
        else {
            continue;
        };
        if !enabled_category_ids.contains(category_id) {
            continue;
        }

        let entry = by_category
            .entry(category_id.clone())
            .or_insert_with(|| RecentCategoryAgg {
                category_id: category_id.clone(),
                period_count: 0,
                last_used_at: period.start_time,
                recent_person_ids: Vec::new(),
            });
        entry.period_count += 1;
        if people_cap > 0
            && entry.recent_person_ids.len() < people_cap
            && !entry.recent_person_ids.contains(person_id)
        {
            entry.recent_person_ids.push(person_id.clone());
        }
    }

    let mut items: Vec<RecentCategoryAgg> = by_category.into_values().collect();
    items.sort_by(|a, b| {
        b.period_count
            .cmp(&a.period_count)
            .then_with(|| b.last_used_at.cmp(&a.last_used_at))
    });
    items.truncate(limit);
    items
}

/// The categories a quick-pick is allowed to suggest. Disabled (and deleted)
/// categories are dropped here so a retired activity is never offered as a
/// shortcut.
async fn enabled_category_ids<A: App + HasDb + Send + Sync>(app: &A) -> Result<HashSet<String>> {
    Ok(app
        .db()
        .list_categories()
        .await
        .map_err(|e| {
            warn!("db error: {:?}", e);
            e
        })?
        .into_iter()
        .filter(|cat| cat.enabled)
        .map(|cat| cat.id)
        .collect())
}

/// The candidate pool for a location's quick-pick: its most recent periods.
async fn recent_periods_for_location<A: App + HasDb + Send + Sync>(
    app: &A,
    location_id: &str,
) -> Result<Vec<db::Period>> {
    app.db()
        .list_periods_for_location(
            location_id,
            false,
            None,
            None,
            db::ListPeriodsPage {
                after: None,
                before: None,
                limit: RECENT_CATEGORIES_LOCATION_SCAN_LIMIT,
                descending: true,
            },
        )
        .await
        .map_err(|e| {
            warn!("db error: {:?}", e);
            e.into()
        })
}

/// The candidate pool for a person's quick-pick: their most recent periods, at
/// any location.
async fn recent_periods_for_person<A: App + HasDb + Send + Sync>(
    app: &A,
    person_id: &str,
) -> Result<Vec<db::Period>> {
    app.db()
        .list_periods_for_person(
            person_id,
            None,
            None,
            None,
            db::ListPeriodsPage {
                after: None,
                before: None,
                limit: RECENT_CATEGORIES_PERSON_SCAN_LIMIT,
                descending: true,
            },
        )
        .await
        .map_err(|e| {
            warn!("db error: {:?}", e);
            e.into()
        })
}

/// Both halves of the kiosk sign-out quick-pick, returned inline by
/// `scanRegister2` so the kiosk needs no second round trip.
///
/// Deliberately has no field arguments: it is built eagerly by the mutation, so
/// there is nothing to resolve lazily and nothing for a caller to tune.
#[derive(SimpleObject)]
pub struct QuickPick<A: App + HasDb + Send + Sync + 'static> {
    /// Categories recently used at the kiosk's own location.
    location_categories: Vec<LocationRecentCategory<A>>,
    /// Categories recently used by the person signing out, at any location.
    person_categories: Vec<PersonRecentCategory<A>>,
}

/// Build the quick-pick for `person_id` signing out at `location_id`.
///
/// The caller is responsible for authorization, and by construction has it: this
/// is only reached from `scanRegister2` once the person has been found to have an
/// open period at the calling kiosk's location. That is what lets the person half
/// span every location — a member signing out at a unit other than their own is
/// standing at the kiosk, and their `Person` record's primary location is irrelevant.
///
/// The three reads run concurrently: this sits on the scan path, with a member
/// waiting at the screen.
pub(super) async fn build_quick_pick<A: App + HasDb + Send + Sync + 'static>(
    app: &A,
    location_id: &str,
    person_id: &str,
) -> Result<QuickPick<A>> {
    let (enabled, location_periods, person_periods) = tokio::try_join!(
        enabled_category_ids(app),
        recent_periods_for_location(app, location_id),
        recent_periods_for_person(app, person_id),
    )?;

    Ok(QuickPick {
        location_categories: rank_recent_categories(
            location_periods.iter(),
            &enabled,
            RECENT_CATEGORIES_LIMIT,
            RECENT_CATEGORIES_PEOPLE_CAP,
        )
        .into_iter()
        .map(LocationRecentCategory::new)
        .collect(),
        // No people cap: "who else did this" is a hint about the location, not
        // something to show someone about their own history.
        person_categories: rank_recent_categories(
            person_periods.iter(),
            &enabled,
            RECENT_CATEGORIES_LIMIT,
            0,
        )
        .into_iter()
        .map(PersonRecentCategory::new)
        .collect(),
    })
}

#[cfg(test)]
mod recent_categories_tests {
    use super::*;

    fn period(id: &str, person_id: &str, category_id: Option<&str>, start_time: u64) -> db::Period {
        guest_or_member_period(id, Some(person_id), category_id, start_time)
    }

    /// A guest period has no `person_id` (and normally no category either).
    fn guest_period(id: &str, category_id: Option<&str>, start_time: u64) -> db::Period {
        guest_or_member_period(id, None, category_id, start_time)
    }

    fn guest_or_member_period(
        id: &str,
        person_id: Option<&str>,
        category_id: Option<&str>,
        start_time: u64,
    ) -> db::Period {
        db::Period {
            id: id.to_string(),
            person_id: person_id.map(|s| s.to_string()),
            guest_name: person_id.is_none().then(|| "A Guest".to_string()),
            comment: None,
            location_id: "loc-1".to_string(),
            category_id: category_id.map(|s| s.to_string()),
            start_time,
            end_time: Some(start_time + 3600),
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

    #[test]
    fn ranks_by_frequency_then_recency() {
        // "cat-a" used twice (older), "cat-b" used once (more recent) — frequency wins.
        let periods = [
            period("p3", "person-1", Some("cat-b"), 300),
            period("p2", "person-1", Some("cat-a"), 200),
            period("p1", "person-1", Some("cat-a"), 100),
        ];
        let enabled: HashSet<String> = ["cat-a", "cat-b"].iter().map(|s| s.to_string()).collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 10, 3);

        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].category_id, "cat-a");
        assert_eq!(ranked[0].period_count, 2);
        assert_eq!(ranked[0].last_used_at, 200);
        assert_eq!(ranked[1].category_id, "cat-b");
        assert_eq!(ranked[1].period_count, 1);
    }

    #[test]
    fn breaks_frequency_ties_by_recency() {
        let periods = [
            period("p2", "person-1", Some("cat-recent"), 200),
            period("p1", "person-1", Some("cat-old"), 100),
        ];
        let enabled: HashSet<String> = ["cat-recent", "cat-old"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 10, 3);

        assert_eq!(ranked[0].category_id, "cat-recent");
        assert_eq!(ranked[1].category_id, "cat-old");
    }

    #[test]
    fn skips_uncategorised_and_disabled_categories() {
        let periods = [
            period("p3", "person-1", None, 300),
            period("p2", "person-1", Some("cat-disabled"), 200),
            period("p1", "person-1", Some("cat-a"), 100),
        ];
        let enabled: HashSet<String> = ["cat-a"].iter().map(|s| s.to_string()).collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 10, 3);

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].category_id, "cat-a");
    }

    #[test]
    fn skips_guest_periods() {
        // Guests have no person_id; they contribute nothing, even if a row somehow
        // carries a category.
        let periods = [
            guest_period("p3", Some("cat-a"), 300),
            guest_period("p2", None, 200),
            period("p1", "person-1", Some("cat-a"), 100),
        ];
        let enabled: HashSet<String> = ["cat-a"].iter().map(|s| s.to_string()).collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 10, 3);

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].category_id, "cat-a");
        assert_eq!(ranked[0].period_count, 1);
        assert_eq!(ranked[0].last_used_at, 100);
        assert_eq!(ranked[0].recent_person_ids, vec!["person-1"]);
    }

    #[test]
    fn caps_and_dedupes_recent_people_in_time_order() {
        // p3 is a repeat visit by person-1, shouldn't duplicate them in the result
        let periods = [
            period("p4", "person-2", Some("cat-a"), 400),
            period("p3", "person-1", Some("cat-a"), 300),
            period("p2", "person-3", Some("cat-a"), 200),
            period("p1", "person-1", Some("cat-a"), 100),
        ];
        let enabled: HashSet<String> = ["cat-a"].iter().map(|s| s.to_string()).collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 10, 3);

        assert_eq!(ranked[0].period_count, 4);
        // capped at 3, most-recently-distinct people first, no duplicate of person-1
        assert_eq!(
            ranked[0].recent_person_ids,
            vec!["person-2", "person-1", "person-3"]
        );
    }

    #[test]
    fn people_cap_zero_collects_no_people() {
        let periods = [period("p1", "person-1", Some("cat-a"), 100)];
        let enabled: HashSet<String> = ["cat-a"].iter().map(|s| s.to_string()).collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 10, 0);

        assert!(ranked[0].recent_person_ids.is_empty());
    }

    #[test]
    fn truncates_to_limit() {
        let periods = [
            period("p3", "person-1", Some("cat-c"), 300),
            period("p2", "person-1", Some("cat-b"), 200),
            period("p1", "person-1", Some("cat-a"), 100),
        ];
        let enabled: HashSet<String> = ["cat-a", "cat-b", "cat-c"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let ranked = rank_recent_categories(periods.iter(), &enabled, 2, 3);

        assert_eq!(ranked.len(), 2);
    }
}
