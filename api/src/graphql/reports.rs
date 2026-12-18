//! A location's activity summed by member, category and day.

use super::auth::require_location_access;
use super::categories::Category;
use super::dashboard::DAY_SECONDS;
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use super::people::Person;
use super::{CategoryId, PersonId};
use crate::app::App;
use crate::app::HasDb;
use crate::db;
use crate::db::PeriodStore;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use async_graphql::dataloader::DataLoader;
use chrono_tz::Australia::Sydney;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tracing::warn;

#[derive(Clone, Debug, PartialEq)]
pub struct MemberPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    person_id: String,
    total_time: i64,
    // The virtual portion of `total_time`. Only populated where a member can
    // mix virtual and non-virtual categories (the flat by-member summary);
    // `None` in per-category contexts, where virtuality is a property of the
    // enclosing category rather than the member. Clients derive the
    // non-virtual portion as `total_time - total_time_virtual`.
    total_time_virtual: Option<i64>,
}

impl<A: App + HasDb + Send + Sync> MemberPeriodSummary<A> {
    fn new(person_id: String, total_time: i64, total_time_virtual: Option<i64>) -> Self {
        Self {
            _marker: Default::default(),
            person_id,
            total_time,
            total_time_virtual,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> MemberPeriodSummary<A> {
    async fn person_id(&self) -> ID {
        ID(self.person_id.clone())
    }

    async fn person(&self, ctx: &Context<'_>) -> Result<Person<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(PersonId(ID(self.person_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load person via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {} missing", self.person_id))
    }

    async fn total_time(&self) -> i64 {
        self.total_time
    }

    async fn total_time_virtual(&self) -> Option<i64> {
        self.total_time_virtual
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CategoryPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    category_id: String,
    total_time: i64,
}

impl<A: App + HasDb + Send + Sync> CategoryPeriodSummary<A> {
    fn new(category_id: String, total_time: i64) -> Self {
        Self {
            _marker: Default::default(),
            category_id,
            total_time,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> CategoryPeriodSummary<A> {
    async fn category_id(&self) -> ID {
        ID(self.category_id.clone())
    }

    async fn category(&self, ctx: &Context<'_>) -> Result<Category<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(CategoryId(ID(self.category_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Category with ID {} missing", self.category_id))
    }

    async fn total_time(&self) -> i64 {
        self.total_time
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberCategoryPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    person_id: String,
    total_time: i64,
    categories: Vec<CategoryPeriodSummary<A>>,
}

impl<A: App + HasDb + Send + Sync> MemberCategoryPeriodSummary<A> {
    fn new(person_id: String, total_time: i64, categories: Vec<CategoryPeriodSummary<A>>) -> Self {
        Self {
            _marker: Default::default(),
            person_id,
            total_time,
            categories,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> MemberCategoryPeriodSummary<A> {
    async fn person_id(&self) -> ID {
        ID(self.person_id.clone())
    }

    async fn person(&self, ctx: &Context<'_>) -> Result<Person<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(PersonId(ID(self.person_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load person via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {} missing", self.person_id))
    }

    async fn total_time(&self) -> i64 {
        self.total_time
    }

    async fn categories(&self) -> &Vec<CategoryPeriodSummary<A>> {
        &self.categories
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CategoryMemberPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    category_id: String,
    total_time: i64,
    members: Vec<MemberPeriodSummary<A>>,
}

impl<A: App + HasDb + Send + Sync> CategoryMemberPeriodSummary<A> {
    fn new(category_id: String, total_time: i64, members: Vec<MemberPeriodSummary<A>>) -> Self {
        Self {
            _marker: Default::default(),
            category_id,
            total_time,
            members,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> CategoryMemberPeriodSummary<A> {
    async fn category_id(&self) -> ID {
        ID(self.category_id.clone())
    }

    async fn category(&self, ctx: &Context<'_>) -> Result<Category<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(CategoryId(ID(self.category_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load category via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Category with ID {} missing", self.category_id))
    }

    async fn total_time(&self) -> i64 {
        self.total_time
    }

    async fn members(&self) -> &Vec<MemberPeriodSummary<A>> {
        &self.members
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayCategoryPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    date: String,
    total_time: i64,
    categories: Vec<CategoryMemberPeriodSummary<A>>,
}

impl<A: App + HasDb + Send + Sync> DayCategoryPeriodSummary<A> {
    fn new(date: String, total_time: i64, categories: Vec<CategoryMemberPeriodSummary<A>>) -> Self {
        Self {
            _marker: Default::default(),
            date,
            total_time,
            categories,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> DayCategoryPeriodSummary<A> {
    async fn date(&self) -> &str {
        &self.date
    }

    async fn total_time(&self) -> i64 {
        self.total_time
    }

    async fn categories(&self) -> &Vec<CategoryMemberPeriodSummary<A>> {
        &self.categories
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemberDayPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    person_id: String,
    total_time: i64,
    period_count: i32,
}

impl<A: App + HasDb + Send + Sync> MemberDayPeriodSummary<A> {
    fn new(person_id: String, total_time: i64, period_count: i32) -> Self {
        Self {
            _marker: Default::default(),
            person_id,
            total_time,
            period_count,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> MemberDayPeriodSummary<A> {
    async fn person_id(&self) -> ID {
        ID(self.person_id.clone())
    }

    async fn person(&self, ctx: &Context<'_>) -> Result<Person<A>> {
        let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
        loader
            .load_one(PersonId(ID(self.person_id.clone())))
            .await
            .map_err(|e| anyhow!("Failed to load person via DataLoader: {}", e))?
            .flatten()
            .ok_or_else(|| anyhow!("Person with ID {} missing", self.person_id))
    }

    async fn total_time(&self) -> i64 {
        self.total_time
    }

    async fn period_count(&self) -> i32 {
        self.period_count
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayMemberPeriodSummary<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    date: String,
    members: Vec<MemberDayPeriodSummary<A>>,
}

impl<A: App + HasDb + Send + Sync> DayMemberPeriodSummary<A> {
    fn new(date: String, members: Vec<MemberDayPeriodSummary<A>>) -> Self {
        Self {
            _marker: Default::default(),
            date,
            members,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> DayMemberPeriodSummary<A> {
    async fn date(&self) -> &str {
        &self.date
    }

    async fn members(&self) -> &Vec<MemberDayPeriodSummary<A>> {
        &self.members
    }
}

/// Pure aggregation for `period_summary_by_day_by_member`: buckets periods by
/// (Sydney-local date, person), tracking `period_count` for every matching
/// period (including still-open ones, so an in-progress check-in still lights
/// up today's cell) alongside `total_time` (only from periods with a known
/// duration — same convention as every other `period_summary_by_*` resolver).
/// Unlike `period_summary_by_day_by_category_by_member`, periods with no
/// category are still counted (unless a `category_filter` is given, in which
/// case a period must match one of the wanted categories).
/// (person_id, total_time, period_count)
type MemberDayBucket = (String, i64, i32);

/// (date, members)
type DayBucket = (String, Vec<MemberDayBucket>);

fn bucket_periods_by_day_and_member(
    periods: &[db::Period],
    category_filter: Option<&[String]>,
) -> Vec<DayBucket> {
    let mut totals_by_day: HashMap<String, HashMap<String, (u64, i32)>> = HashMap::new();
    for period in periods {
        // Guests have no person_id — exclude them, same as every other
        // period_summary_by_* resolver.
        let Some(person_id) = period.person_id.clone() else {
            continue;
        };
        if let Some(wanted) = category_filter
            && !wanted
                .iter()
                .any(|id| period.category_id.as_deref() == Some(id.as_str()))
        {
            continue;
        }
        let date = unix_to_sydney_date(period.start_time);
        let entry = totals_by_day
            .entry(date)
            .or_default()
            .entry(person_id)
            .or_insert((0, 0));
        entry.1 += 1;
        if let Some(duration) = period_duration(period) {
            entry.0 += duration;
        }
    }

    let mut rows: Vec<DayBucket> = totals_by_day
        .into_iter()
        .map(|(date, totals_by_member)| {
            let mut members: Vec<MemberDayBucket> = totals_by_member
                .into_iter()
                .map(|(person_id, (total_time, period_count))| {
                    (person_id, total_time as i64, period_count)
                })
                .collect();
            members.sort_by_key(|(_, total_time, _)| std::cmp::Reverse(*total_time));
            (date, members)
        })
        .collect();
    rows.sort_by(|(a, _), (b, _)| a.cmp(b));

    rows
}

fn period_duration(period: &db::Period) -> Option<u64> {
    period
        .end_time
        .and_then(|end_time| end_time.checked_sub(period.start_time))
}

/// Loads `category_id -> is_virtual` for the given category ids via the
/// request-scoped category DataLoader (BatchGetItem + per-request cache, shared
/// with any row-level `category` field resolution). Avoids a full-table scan of
/// the category table. Unknown ids are simply absent from the returned map, so
/// callers treat missing lookups as non-virtual.
async fn load_category_virtual_map<A: App + HasDb + Send + Sync + 'static>(
    ctx: &Context<'_>,
    category_ids: impl IntoIterator<Item = String>,
) -> Result<HashMap<String, bool>> {
    let distinct: HashSet<String> = category_ids.into_iter().collect();
    if distinct.is_empty() {
        return Ok(HashMap::new());
    }
    let loader = ctx.data_unchecked::<DataLoader<DatabaseLoader<A>>>();
    let keys: Vec<CategoryId> = distinct.into_iter().map(|id| CategoryId(ID(id))).collect();
    let loaded = loader
        .load_many(keys)
        .await
        .map_err(|e| anyhow!("Failed to load categories via DataLoader: {}", e))?;
    Ok(loaded
        .into_values()
        .flatten()
        .map(|cat| (cat.rec.id.clone(), cat.rec.is_virtual))
        .collect())
}

fn unix_to_sydney_date(unix: u64) -> String {
    chrono::DateTime::from_timestamp(unix as i64, 0)
        .unwrap_or(chrono::DateTime::UNIX_EPOCH)
        .with_timezone(&Sydney)
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}

// Cap requested in review of the attendance heatmap (PR #50): scanning a
// long range for `period_summary_by_day_by_member` costs DB usage that
// scales with the time covered, so bound it to a year (+1 day to cover a
// leap year) rather than letting the client request an unbounded range.
// Lifting this in future would mean building an aggregation table.
const MAX_HEATMAP_RANGE_SECONDS: i64 = 366 * DAY_SECONDS as i64;

impl<A: App + HasDb + Send + Sync> Location<A> {
    /// Resolves `Location.periodSummaryByMember`.
    pub(super) async fn load_period_summary_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
        categories: Option<Vec<ID>>,
    ) -> Result<Vec<MemberPeriodSummary<A>>> {
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let range_start = u64::try_from(start_time)
            .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
        let range_end = u64::try_from(end_time)
            .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;
        let category_filter: Option<Vec<String>> =
            categories.map(|cs| cs.into_iter().map(|c| c.0).collect());

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let periods = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_start, range_end)),
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: i32::MAX,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        let category_virtual_by_id = load_category_virtual_map::<A>(
            ctx,
            periods.iter().filter_map(|p| p.category_id.clone()),
        )
        .await?;

        // (total_time, total_time_virtual) per member. A member can mix virtual
        // and non-virtual categories, so the virtual split is tracked here.
        let mut totals_by_member: HashMap<String, (u64, u64)> = HashMap::new();
        for period in periods {
            let Some(person_id) = period.person_id.clone() else {
                continue;
            };
            if let Some(ref wanted) = category_filter
                && !wanted
                    .iter()
                    .any(|id| period.category_id.as_deref() == Some(id.as_str()))
            {
                continue;
            }
            if let Some(duration) = period_duration(&period) {
                let is_virtual = period
                    .category_id
                    .as_deref()
                    .and_then(|id| category_virtual_by_id.get(id))
                    .copied()
                    .unwrap_or(false);
                let entry = totals_by_member.entry(person_id).or_insert((0, 0));
                entry.0 += duration;
                if is_virtual {
                    entry.1 += duration;
                }
            }
        }

        let mut rows: Vec<MemberPeriodSummary<A>> = totals_by_member
            .into_iter()
            .map(|(person_id, (total_time, total_time_virtual))| {
                MemberPeriodSummary::new(
                    person_id,
                    total_time as i64,
                    Some(total_time_virtual as i64),
                )
            })
            .collect();
        rows.sort_by_key(|b| std::cmp::Reverse(b.total_time));

        Ok(rows)
    }

    /// Resolves `Location.periodSummaryByCategory`.
    pub(super) async fn load_period_summary_by_category(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<CategoryPeriodSummary<A>>> {
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let range_start = u64::try_from(start_time)
            .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
        let range_end = u64::try_from(end_time)
            .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let periods = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_start, range_end)),
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: i32::MAX,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        let mut totals_by_category: HashMap<String, u64> = HashMap::new();
        for period in periods {
            if let (Some(category_id), Some(duration)) =
                (period.category_id.clone(), period_duration(&period))
            {
                *totals_by_category.entry(category_id).or_insert(0) += duration;
            }
        }

        let mut rows: Vec<CategoryPeriodSummary<A>> = totals_by_category
            .into_iter()
            .map(|(category_id, total_time)| {
                CategoryPeriodSummary::new(category_id, total_time as i64)
            })
            .collect();
        rows.sort_by_key(|b| std::cmp::Reverse(b.total_time));

        Ok(rows)
    }

    /// Resolves `Location.periodSummaryByMemberByCategory`.
    pub(super) async fn load_period_summary_by_member_by_category(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<MemberCategoryPeriodSummary<A>>> {
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let range_start = u64::try_from(start_time)
            .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
        let range_end = u64::try_from(end_time)
            .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let periods = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_start, range_end)),
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: i32::MAX,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        let mut totals_by_member: HashMap<String, HashMap<String, u64>> = HashMap::new();
        for period in periods {
            let Some(person_id) = period.person_id.clone() else {
                continue;
            };
            if let (Some(category_id), Some(duration)) =
                (period.category_id.clone(), period_duration(&period))
            {
                *totals_by_member
                    .entry(person_id)
                    .or_default()
                    .entry(category_id)
                    .or_insert(0) += duration;
            }
        }

        let mut rows = totals_by_member
            .into_iter()
            .map(|(person_id, totals_by_category)| {
                let mut categories: Vec<CategoryPeriodSummary<A>> = totals_by_category
                    .into_iter()
                    .map(|(category_id, total_time)| {
                        CategoryPeriodSummary::new(category_id, total_time as i64)
                    })
                    .collect();
                categories.sort_by_key(|b| std::cmp::Reverse(b.total_time));
                let total_time = categories.iter().map(|c| c.total_time).sum::<i64>();

                MemberCategoryPeriodSummary::new(person_id, total_time, categories)
            })
            .collect::<Vec<MemberCategoryPeriodSummary<A>>>();
        rows.sort_by_key(|b| std::cmp::Reverse(b.total_time));

        Ok(rows)
    }

    /// Resolves `Location.periodSummaryByCategoryByMember`.
    pub(super) async fn load_period_summary_by_category_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<CategoryMemberPeriodSummary<A>>> {
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let range_start = u64::try_from(start_time)
            .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
        let range_end = u64::try_from(end_time)
            .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let periods = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_start, range_end)),
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: i32::MAX,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        // Virtuality is a property of the category, exposed via each row's
        // `category { isVirtual }` field, so no per-member split is computed here.
        let mut totals_by_category: HashMap<String, HashMap<String, u64>> = HashMap::new();
        for period in periods {
            let Some(person_id) = period.person_id.clone() else {
                continue;
            };
            if let (Some(category_id), Some(duration)) =
                (period.category_id.clone(), period_duration(&period))
            {
                *totals_by_category
                    .entry(category_id)
                    .or_default()
                    .entry(person_id)
                    .or_insert(0) += duration;
            }
        }

        let mut rows = totals_by_category
            .into_iter()
            .map(|(category_id, totals_by_member)| {
                let mut members: Vec<MemberPeriodSummary<A>> = totals_by_member
                    .into_iter()
                    .map(|(person_id, total_time)| {
                        MemberPeriodSummary::new(person_id, total_time as i64, None)
                    })
                    .collect();
                members.sort_by_key(|b| std::cmp::Reverse(b.total_time));
                let total_time = members.iter().map(|m| m.total_time).sum::<i64>();

                CategoryMemberPeriodSummary::new(category_id, total_time, members)
            })
            .collect::<Vec<CategoryMemberPeriodSummary<A>>>();
        rows.sort_by_key(|b| std::cmp::Reverse(b.total_time));

        Ok(rows)
    }

    /// Resolves `Location.periodSummaryByDayByCategoryByMember`.
    pub(super) async fn load_period_summary_by_day_by_category_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
    ) -> Result<Vec<DayCategoryPeriodSummary<A>>> {
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        let range_start = u64::try_from(start_time)
            .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
        let range_end = u64::try_from(end_time)
            .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let periods = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_start, range_end)),
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: i32::MAX,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        // Virtuality is a property of the category, exposed via each row's
        // `category { isVirtual }` field, so no per-member split is computed here.
        let mut totals_by_day: HashMap<String, HashMap<String, HashMap<String, u64>>> =
            HashMap::new();
        for period in periods {
            let Some(person_id) = period.person_id.clone() else {
                continue;
            };
            if let (Some(category_id), Some(duration)) =
                (period.category_id.clone(), period_duration(&period))
            {
                let date = unix_to_sydney_date(period.start_time);
                *totals_by_day
                    .entry(date)
                    .or_default()
                    .entry(category_id)
                    .or_default()
                    .entry(person_id)
                    .or_insert(0) += duration;
            }
        }

        let mut rows = totals_by_day
            .into_iter()
            .map(|(date, totals_by_category)| {
                let mut categories: Vec<CategoryMemberPeriodSummary<A>> = totals_by_category
                    .into_iter()
                    .map(|(category_id, totals_by_member)| {
                        let mut members: Vec<MemberPeriodSummary<A>> = totals_by_member
                            .into_iter()
                            .map(|(person_id, total_time)| {
                                MemberPeriodSummary::new(person_id, total_time as i64, None)
                            })
                            .collect();
                        members.sort_by_key(|m| std::cmp::Reverse(m.total_time));
                        let total_time = members.iter().map(|m| m.total_time).sum::<i64>();

                        CategoryMemberPeriodSummary::new(category_id, total_time, members)
                    })
                    .collect();
                categories.sort_by_key(|c| std::cmp::Reverse(c.total_time));
                let total_time = categories.iter().map(|c| c.total_time).sum::<i64>();

                DayCategoryPeriodSummary::new(date, total_time, categories)
            })
            .collect::<Vec<DayCategoryPeriodSummary<A>>>();
        rows.sort_by(|a, b| b.date.cmp(&a.date));

        Ok(rows)
    }

    /// Resolves `Location.periodSummaryByDayByMember`.
    pub(super) async fn load_period_summary_by_day_by_member(
        &self,
        ctx: &Context<'_>,
        start_time: i64,
        end_time: i64,
        categories: Option<Vec<ID>>,
    ) -> Result<Vec<DayMemberPeriodSummary<A>>> {
        if start_time >= end_time {
            return Err(anyhow!("start_time must be before end_time"));
        }
        if end_time - start_time > MAX_HEATMAP_RANGE_SECONDS {
            return Err(anyhow!("time range must not exceed 1 year"));
        }
        let range_start = u64::try_from(start_time)
            .map_err(|_| anyhow!("start_time must be a non-negative unix timestamp"))?;
        let range_end = u64::try_from(end_time)
            .map_err(|_| anyhow!("end_time must be a non-negative unix timestamp"))?;
        let category_filter: Option<Vec<String>> =
            categories.map(|cs| cs.into_iter().map(|c| c.0).collect());

        require_location_access(ctx, &self.rec.id)?;
        let app = ctx.data_unchecked::<Arc<A>>();
        let periods = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_start, range_end)),
                None,
                db::ListPeriodsPage {
                    after: None,
                    before: None,
                    limit: i32::MAX,
                    descending: true,
                },
            )
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        let rows = bucket_periods_by_day_and_member(&periods, category_filter.as_deref())
            .into_iter()
            .map(|(date, members)| {
                let members = members
                    .into_iter()
                    .map(|(person_id, total_time, period_count)| {
                        MemberDayPeriodSummary::new(person_id, total_time, period_count)
                    })
                    .collect();
                DayMemberPeriodSummary::new(date, members)
            })
            .collect();

        Ok(rows)
    }
}

#[cfg(test)]
mod period_summary_by_day_by_member_tests {
    use super::*;

    fn period(
        id: &str,
        person_id: &str,
        category_id: Option<&str>,
        start_time: u64,
        end_time: Option<u64>,
    ) -> db::Period {
        db::Period {
            id: id.to_string(),
            person_id: Some(person_id.to_string()),
            guest_name: None,
            comment: None,
            location_id: "loc-1".to_string(),
            category_id: category_id.map(|s| s.to_string()),
            start_time,
            end_time,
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
    fn counts_uncategorised_periods() {
        // period_summary_by_day_by_category_by_member would drop this entirely
        // since it has no category — this resolver must still count it.
        let periods = [period("p1", "person-1", None, 100, Some(3700))];

        let rows = bucket_periods_by_day_and_member(&periods, None);

        assert_eq!(rows.len(), 1);
        let (date, members) = &rows[0];
        assert_eq!(date, "1970-01-01");
        assert_eq!(members, &[("person-1".to_string(), 3600, 1)]);
    }

    #[test]
    fn open_period_counts_but_contributes_no_time() {
        let periods = [period("p1", "person-1", None, 100, None)];

        let rows = bucket_periods_by_day_and_member(&periods, None);

        let (_, members) = &rows[0];
        assert_eq!(members, &[("person-1".to_string(), 0, 1)]);
    }

    #[test]
    fn category_filter_excludes_non_matching_periods() {
        let periods = [
            period("p1", "person-1", Some("cat-a"), 100, Some(3700)),
            period("p2", "person-1", Some("cat-b"), 200, Some(3800)),
        ];

        let rows = bucket_periods_by_day_and_member(&periods, Some(&["cat-a".to_string()]));

        let (_, members) = &rows[0];
        assert_eq!(members, &[("person-1".to_string(), 3600, 1)]);
    }

    #[test]
    fn category_filter_matches_any_of_multiple_wanted_categories() {
        let periods = [
            period("p1", "person-1", Some("cat-a"), 100, Some(3700)),
            period("p2", "person-1", Some("cat-b"), 200, Some(3800)),
            period("p3", "person-1", Some("cat-c"), 300, Some(3900)),
        ];

        let rows = bucket_periods_by_day_and_member(
            &periods,
            Some(&["cat-a".to_string(), "cat-b".to_string()]),
        );

        let (_, members) = &rows[0];
        assert_eq!(members, &[("person-1".to_string(), 7200, 2)]);
    }

    #[test]
    fn buckets_multiple_days_and_members_separately() {
        let one_day = 86_400;
        let periods = [
            period("p1", "person-1", None, 100, Some(200)),
            period("p2", "person-2", None, 300, Some(500)),
            period("p3", "person-1", None, one_day + 100, Some(one_day + 400)),
        ];

        let rows = bucket_periods_by_day_and_member(&periods, None);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "1970-01-01");
        assert_eq!(rows[1].0, "1970-01-02");
        let mut day_one_members = rows[0].1.clone();
        day_one_members.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            day_one_members,
            vec![
                ("person-1".to_string(), 100, 1),
                ("person-2".to_string(), 200, 1)
            ]
        );
        assert_eq!(rows[1].1, vec![("person-1".to_string(), 300, 1)]);
    }
}
