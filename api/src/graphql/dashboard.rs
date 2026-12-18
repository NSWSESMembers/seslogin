//! A location's dashboard summary and badge leaderboard.

use super::PersonId;
use super::auth::require_location_access;
use super::dataloader::DatabaseLoader;
use super::locations::Location;
use super::people::Person;
use super::sessions::ONLINE_SESSION_SECONDS;
use crate::app::App;
use crate::app::HasDb;
use crate::badges;
use crate::db;
use crate::db::ListSessionsQuery;
use crate::db::{CategoryStore, PeriodStore, PersonStore, SessionStore};
use crate::trophies;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use async_graphql::SimpleObject;
use async_graphql::dataloader::DataLoader;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::warn;

#[derive(SimpleObject, Clone, Debug)]
pub struct DashboardDailyPeriodSummary {
    pub day_start: i64,
    pub period_count: i64,
    pub total_time: i64,
    // Only the virtual portion is sent; clients derive the non-virtual portion
    // as `period_count - period_count_virtual` (period counts/times are additive).
    pub period_count_virtual: i64,
    pub total_time_virtual: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct DashboardCategoryPeriodSummary {
    pub category_id: Option<String>,
    pub category_name: String,
    pub period_count: i64,
    pub total_time: i64,
    pub is_virtual: bool,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct LocationDashboardSummary {
    pub as_of: i64,
    pub total_members: i64,
    pub active_members_24h: i64,
    // Active-member counts are set cardinalities: a member can be active both
    // virtually and non-virtually in the same window, so total != virtual +
    // non_virtual and neither split is derivable from the other. Send both.
    pub active_members_24h_virtual: i64,
    pub active_members_24h_non_virtual: i64,
    pub active_members_30d: i64,
    // Check-in counts and total time are additive, so only the virtual portion
    // is sent; clients derive non-virtual by subtracting from the total.
    pub check_ins_24h: i64,
    pub check_ins_24h_virtual: i64,
    pub check_ins_7d: i64,
    pub check_ins_7d_virtual: i64,
    pub total_time_7d: i64,
    pub total_time_7d_virtual: i64,
    // Average duration is not additive (avg_total != avg_virtual + avg_non_virtual
    // and is not recoverable by subtraction), so both splits are sent explicitly.
    pub avg_completed_duration_7d: i64,
    pub avg_completed_duration_7d_virtual: i64,
    pub avg_completed_duration_7d_non_virtual: i64,
    pub total_kiosks: i64,
    pub online_kiosks: i64,
    pub recently_active_kiosks: i64,
    pub last_successful_member_sync: Option<i64>,
    pub daily_periods_7d: Vec<DashboardDailyPeriodSummary>,
    pub top_categories_7d: Vec<DashboardCategoryPeriodSummary>,
}

#[derive(Clone, Debug, PartialEq, SimpleObject)]
pub struct BadgeTierCount {
    pub tier: String,
    pub count: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocationBadgeLeaderboardEntry<A: App + HasDb + Send + Sync> {
    _marker: std::marker::PhantomData<A>,
    person_id: String,
    rank: i64,
    badge_count: i64,
    recent_badge_count_7d: i64,
    latest_badge_award_at: i64,
    tier_counts: Vec<BadgeTierCount>,
    /// Gold, silver and bronze badges: breaks a tie on `badge_count`, as for The Sash
    /// (`trophies::medal_count`).
    medals: [u64; 3],
}

impl<A: App + HasDb + Send + Sync> LocationBadgeLeaderboardEntry<A> {
    fn new(
        person_id: String,
        badge_count: i64,
        recent_badge_count_7d: i64,
        latest_badge_award_at: i64,
        tier_counts: Vec<BadgeTierCount>,
        medals: [u64; 3],
    ) -> Self {
        Self {
            _marker: Default::default(),
            person_id,
            // Assigned by `assign_leaderboard_ranks` once the board is sorted.
            rank: 0,
            badge_count,
            recent_badge_count_7d,
            latest_badge_award_at,
            tier_counts,
            medals,
        }
    }
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> LocationBadgeLeaderboardEntry<A> {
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

    /// 1-based place on the board, ordered as The Sash is decided: most badges, then on
    /// the same number more gold badges, then silver, then bronze. Members level on all
    /// of those share a place, and the next place skips past them (1, 1, 3), so it is not
    /// the row's index; within a shared place, whoever reached that count first is
    /// listed first.
    async fn rank(&self) -> i64 {
        self.rank
    }

    async fn badge_count(&self) -> i64 {
        self.badge_count
    }

    async fn recent_badge_count_7d(&self) -> i64 {
        self.recent_badge_count_7d
    }

    async fn latest_badge_award_at(&self) -> i64 {
        self.latest_badge_award_at
    }

    async fn tier_counts(&self) -> Vec<BadgeTierCount> {
        self.tier_counts.clone()
    }
}

/// Order a leaderboard as The Sash is decided: most badges, then more gold, silver and
/// bronze badges, then whoever reached their count first (their latest badge is the one
/// that reached it), then by person ID so the order is stable.
fn sort_leaderboard<A: App + HasDb + Send + Sync>(
    leaderboard: &mut [LocationBadgeLeaderboardEntry<A>],
) {
    leaderboard.sort_by(|a, b| {
        b.badge_count
            .cmp(&a.badge_count)
            .then_with(|| b.medals.cmp(&a.medals))
            .then_with(|| a.latest_badge_award_at.cmp(&b.latest_badge_award_at))
            .then_with(|| a.person_id.cmp(&b.person_id))
    });
}

/// Number a leaderboard already sorted by [`sort_leaderboard`], using standard
/// competition ranking: rows level on badge count and medals share a place, and the
/// following place skips the tied rows (1, 1, 3). Who got there first still decides the
/// order *within* a tie, but not the place.
fn assign_leaderboard_ranks<A: App + HasDb + Send + Sync>(
    leaderboard: &mut [LocationBadgeLeaderboardEntry<A>],
) {
    let mut previous: Option<((i64, [u64; 3]), i64)> = None;
    for (idx, entry) in leaderboard.iter_mut().enumerate() {
        let key = (entry.badge_count, entry.medals);
        let rank = match previous {
            Some((previous_key, rank)) if previous_key == key => rank,
            _ => idx as i64 + 1,
        };
        entry.rank = rank;
        previous = Some((key, rank));
    }
}

pub(super) const DAY_SECONDS: u64 = 24 * 60 * 60;

const THIRTY_DAYS_SECONDS: u64 = 30 * DAY_SECONDS;

const SEVEN_DAYS_SECONDS: u64 = 7 * DAY_SECONDS;

impl<A: App + HasDb + Send + Sync> Location<A> {
    /// Resolves `Location.dashboardSummary`.
    pub(super) async fn load_dashboard_summary(
        &self,
        ctx: &Context<'_>,
        as_of: Option<i64>,
    ) -> Result<LocationDashboardSummary> {
        require_location_access(ctx, &self.rec.id)?;

        let as_of_ts = match as_of {
            Some(ts) if ts > 0 => {
                u64::try_from(ts).map_err(|_| anyhow!("as_of must be positive"))?
            }
            Some(_) => return Err(anyhow!("as_of must be positive")),
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| anyhow!("system clock is before unix epoch"))?
                .as_secs(),
        };

        let day_floor = as_of_ts / DAY_SECONDS;
        let day_start_floor = day_floor.saturating_sub(6);
        let range_30d_start = as_of_ts.saturating_sub(THIRTY_DAYS_SECONDS);
        let range_24h_start = as_of_ts.saturating_sub(DAY_SECONDS);
        let range_7d_start = as_of_ts.saturating_sub(SEVEN_DAYS_SECONDS);

        let app = ctx.data_unchecked::<Arc<A>>();

        let members = app
            .db()
            .list_members_for_location(&self.rec.id, true)
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        let categories = app.db().list_categories().await.map_err(|e| {
            warn!("db error: {:?}", e);
            e
        })?;
        let category_name_by_id: HashMap<String, String> = categories
            .iter()
            .map(|cat| (cat.id.clone(), cat.name.clone()))
            .collect();
        let category_virtual_by_id: HashMap<String, bool> = categories
            .iter()
            .map(|cat| (cat.id.clone(), cat.is_virtual))
            .collect();

        let periods_30d = app
            .db()
            .list_periods_for_location(
                &self.rec.id,
                false,
                Some((range_30d_start, as_of_ts)),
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

        // Replaced kiosks (key released to another entry) stay in this listing so admins
        // can see them, but they are leftovers, not kiosks — they must not count towards
        // the dashboard totals.
        let sessions: Vec<db::Session> = app
            .db()
            .list_sessions(ListSessionsQuery::ByLocation(self.rec.id.to_string()))
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?
            .into_iter()
            .filter(|session| session.is_live())
            .collect();

        // Only totals and the virtual portion are tracked for additive metrics
        // (counts/time); clients derive the non-virtual portion by subtraction.
        // Active-member counts and average durations are not additive, so their
        // non-virtual splits are tracked and sent explicitly.
        #[derive(Default, Clone, Copy)]
        struct DailyBucket {
            count: i64,
            time: i64,
            count_virtual: i64,
            time_virtual: i64,
        }

        let mut active_members_30d: HashSet<String> = HashSet::new();
        let mut active_members_24h: HashSet<String> = HashSet::new();
        let mut active_members_24h_virtual: HashSet<String> = HashSet::new();
        let mut active_members_24h_non_virtual: HashSet<String> = HashSet::new();
        let mut check_ins_24h: i64 = 0;
        let mut check_ins_24h_virtual: i64 = 0;
        let mut check_ins_7d: i64 = 0;
        let mut check_ins_7d_virtual: i64 = 0;
        let mut total_time_7d: i64 = 0;
        let mut total_time_7d_virtual: i64 = 0;
        let mut completed_total_time_7d: i64 = 0;
        let mut completed_count_7d: i64 = 0;
        let mut completed_total_time_7d_virtual: i64 = 0;
        let mut completed_count_7d_virtual: i64 = 0;
        let mut completed_total_time_7d_non_virtual: i64 = 0;
        let mut completed_count_7d_non_virtual: i64 = 0;
        let mut daily_counts: HashMap<u64, DailyBucket> = HashMap::new();
        let mut category_totals_7d: HashMap<Option<String>, (i64, i64)> = HashMap::new();

        for period in periods_30d {
            // Guests have no person_id — exclude them from all dashboard metrics.
            let Some(person_id) = period.person_id.clone() else {
                continue;
            };
            let period_is_virtual = period
                .category_id
                .as_deref()
                .and_then(|id| category_virtual_by_id.get(id))
                .copied()
                .unwrap_or(false);

            active_members_30d.insert(person_id.clone());

            if period.start_time >= range_24h_start {
                active_members_24h.insert(person_id.clone());
                check_ins_24h += 1;
                if period_is_virtual {
                    active_members_24h_virtual.insert(person_id.clone());
                    check_ins_24h_virtual += 1;
                } else {
                    active_members_24h_non_virtual.insert(person_id.clone());
                }
            }

            if period.start_time >= range_7d_start {
                check_ins_7d += 1;
                if period_is_virtual {
                    check_ins_7d_virtual += 1;
                }

                let day = period.start_time / DAY_SECONDS;
                if day >= day_start_floor && day <= day_floor {
                    let bucket = daily_counts.entry(day).or_default();
                    bucket.count += 1;

                    let bounded_end = std::cmp::min(period.end_time.unwrap_or(as_of_ts), as_of_ts);
                    let duration = bounded_end.saturating_sub(period.start_time);
                    let duration_i64 =
                        i64::try_from(duration).map_err(|_| anyhow!("period duration overflow"))?;
                    bucket.time += duration_i64;
                    total_time_7d += duration_i64;
                    if period_is_virtual {
                        bucket.count_virtual += 1;
                        bucket.time_virtual += duration_i64;
                        total_time_7d_virtual += duration_i64;
                    }

                    let category_bucket = category_totals_7d
                        .entry(period.category_id.clone())
                        .or_insert((0, 0));
                    category_bucket.0 += 1;
                    category_bucket.1 += duration_i64;

                    if let Some(end_time) = period.end_time
                        && end_time >= period.start_time
                    {
                        let completed_duration = end_time - period.start_time;
                        let completed_duration_i64 = i64::try_from(completed_duration)
                            .map_err(|_| anyhow!("period duration overflow"))?;
                        completed_total_time_7d += completed_duration_i64;
                        completed_count_7d += 1;
                        if period_is_virtual {
                            completed_total_time_7d_virtual += completed_duration_i64;
                            completed_count_7d_virtual += 1;
                        } else {
                            completed_total_time_7d_non_virtual += completed_duration_i64;
                            completed_count_7d_non_virtual += 1;
                        }
                    }
                }
            }
        }

        let avg_completed_duration_7d = if completed_count_7d > 0 {
            completed_total_time_7d / completed_count_7d
        } else {
            0
        };
        let avg_completed_duration_7d_virtual = if completed_count_7d_virtual > 0 {
            completed_total_time_7d_virtual / completed_count_7d_virtual
        } else {
            0
        };
        let avg_completed_duration_7d_non_virtual = if completed_count_7d_non_virtual > 0 {
            completed_total_time_7d_non_virtual / completed_count_7d_non_virtual
        } else {
            0
        };

        let total_kiosks = i64::try_from(sessions.len()).map_err(|_| anyhow!("too many kiosks"))?;
        let online_kiosks = i64::try_from(
            sessions
                .iter()
                .filter(|session| {
                    session
                        .last_contact
                        .is_some_and(|last| as_of_ts.saturating_sub(last) <= ONLINE_SESSION_SECONDS)
                })
                .count(),
        )
        .map_err(|_| anyhow!("too many kiosks"))?;
        let recently_active_kiosks = i64::try_from(
            sessions
                .iter()
                .filter(|session| {
                    session
                        .last_contact
                        .is_some_and(|last| as_of_ts.saturating_sub(last) <= DAY_SECONDS)
                })
                .count(),
        )
        .map_err(|_| anyhow!("too many kiosks"))?;

        let mut daily_periods_7d: Vec<DashboardDailyPeriodSummary> = Vec::new();
        for day in day_start_floor..=day_floor {
            let day_start = day.saturating_mul(DAY_SECONDS);
            let bucket = daily_counts.get(&day).copied().unwrap_or_default();
            daily_periods_7d.push(DashboardDailyPeriodSummary {
                day_start: i64::try_from(day_start).map_err(|_| anyhow!("timestamp overflow"))?,
                period_count: bucket.count,
                total_time: bucket.time,
                period_count_virtual: bucket.count_virtual,
                total_time_virtual: bucket.time_virtual,
            });
        }

        let mut top_categories_7d: Vec<DashboardCategoryPeriodSummary> = category_totals_7d
            .into_iter()
            .map(|(category_id, (period_count, total_time))| {
                let category_name = match category_id.as_ref() {
                    Some(id) => category_name_by_id
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| "Unknown category".to_string()),
                    None => "Uncategorised".to_string(),
                };
                let is_virtual = category_id
                    .as_ref()
                    .and_then(|id| category_virtual_by_id.get(id))
                    .copied()
                    .unwrap_or(false);

                DashboardCategoryPeriodSummary {
                    category_id,
                    category_name,
                    period_count,
                    total_time,
                    is_virtual,
                }
            })
            .collect();
        top_categories_7d.sort_by(|a, b| {
            b.period_count
                .cmp(&a.period_count)
                .then_with(|| b.total_time.cmp(&a.total_time))
        });
        top_categories_7d.truncate(5);

        Ok(LocationDashboardSummary {
            as_of: i64::try_from(as_of_ts).map_err(|_| anyhow!("timestamp overflow"))?,
            total_members: i64::try_from(members.len()).map_err(|_| anyhow!("too many members"))?,
            active_members_24h: i64::try_from(active_members_24h.len())
                .map_err(|_| anyhow!("too many members"))?,
            active_members_24h_virtual: i64::try_from(active_members_24h_virtual.len())
                .map_err(|_| anyhow!("too many members"))?,
            active_members_24h_non_virtual: i64::try_from(active_members_24h_non_virtual.len())
                .map_err(|_| anyhow!("too many members"))?,
            active_members_30d: i64::try_from(active_members_30d.len())
                .map_err(|_| anyhow!("too many members"))?,
            check_ins_24h,
            check_ins_24h_virtual,
            check_ins_7d,
            check_ins_7d_virtual,
            total_time_7d,
            total_time_7d_virtual,
            avg_completed_duration_7d,
            avg_completed_duration_7d_virtual,
            avg_completed_duration_7d_non_virtual,
            total_kiosks,
            online_kiosks,
            recently_active_kiosks,
            last_successful_member_sync: self.rec.last_successful_member_sync.map(|t| t as i64),
            daily_periods_7d,
            top_categories_7d,
        })
    }

    /// Resolves `Location.badgeLeaderboard`.
    pub(super) async fn load_badge_leaderboard(
        &self,
        ctx: &Context<'_>,
        limit: Option<i32>,
    ) -> Result<Vec<LocationBadgeLeaderboardEntry<A>>> {
        require_location_access(ctx, &self.rec.id)?;

        let as_of_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| anyhow!("system clock is before unix epoch"))?
            .as_secs();
        let recent_cutoff = as_of_ts.saturating_sub(SEVEN_DAYS_SECONDS);

        let requested_limit = limit.unwrap_or(10);
        if requested_limit <= 0 {
            return Err(anyhow!("limit must be positive"));
        }
        let limit_usize = usize::try_from(requested_limit)
            .map_err(|_| anyhow!("limit must be a positive integer"))?;

        let app = ctx.data_unchecked::<Arc<A>>();
        let people = app
            .db()
            .list_members_for_location(&self.rec.id, true)
            .await
            .map_err(|e| {
                warn!("db error: {:?}", e);
                e
            })?;

        let mut leaderboard: Vec<LocationBadgeLeaderboardEntry<A>> = people
            .into_iter()
            .filter_map(|person| {
                let state = badges::read_state(&person.id, person.badge_state.as_deref())?;
                let awards = badges::awards_in_range(&state, &self.rec.id, 0, as_of_ts);
                if awards.is_empty() {
                    return None;
                }

                let badge_count = i64::try_from(awards.len()).ok()?;
                let recent_badge_count_7d = i64::try_from(
                    awards
                        .iter()
                        .filter(|award| award.awarded_at >= recent_cutoff)
                        .count(),
                )
                .ok()?;
                let latest_badge_award_at = i64::try_from(
                    awards
                        .iter()
                        .map(|award| award.awarded_at)
                        .max()
                        .unwrap_or(0),
                )
                .ok()?;

                let mut tier_totals: HashMap<String, i64> = HashMap::new();
                for award in &awards {
                    *tier_totals.entry(award.badge.tier.clone()).or_insert(0) += 1;
                }
                let tier_counts = tier_totals
                    .into_iter()
                    .map(|(tier, count)| BadgeTierCount { tier, count })
                    .collect();
                let medals =
                    trophies::medal_count(awards.iter().map(|award| award.badge.tier.as_str()));

                Some(LocationBadgeLeaderboardEntry::new(
                    person.id,
                    badge_count,
                    recent_badge_count_7d,
                    latest_badge_award_at,
                    tier_counts,
                    medals,
                ))
            })
            .collect();

        sort_leaderboard(&mut leaderboard);
        leaderboard.truncate(limit_usize.min(100));
        assign_leaderboard_ranks(&mut leaderboard);

        Ok(leaderboard)
    }
}

#[cfg(test)]
mod leaderboard_rank_tests {
    use super::*;
    use crate::app::MyApp;
    use crate::{mockdb, mockmail, mockqueue, mockrealtime};

    type TestApp =
        MyApp<mockdb::Handler, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

    fn ranks(badge_counts: &[i64]) -> Vec<i64> {
        let mut board: Vec<LocationBadgeLeaderboardEntry<TestApp>> = badge_counts
            .iter()
            .enumerate()
            .map(|(idx, &count)| {
                LocationBadgeLeaderboardEntry::new(format!("p{idx}"), count, 0, 0, vec![], [0; 3])
            })
            .collect();
        assign_leaderboard_ranks(&mut board);
        board.iter().map(|entry| entry.rank).collect()
    }

    /// `(person, badge count, [gold, silver, bronze], latest award)`, in any order, sorted
    /// and ranked as the API returns them.
    fn board(rows: &[(&str, i64, [u64; 3], i64)]) -> Vec<(String, i64)> {
        let mut board: Vec<LocationBadgeLeaderboardEntry<TestApp>> = rows
            .iter()
            .map(|&(person, count, medals, latest)| {
                LocationBadgeLeaderboardEntry::new(
                    person.to_string(),
                    count,
                    0,
                    latest,
                    vec![],
                    medals,
                )
            })
            .collect();
        sort_leaderboard(&mut board);
        assign_leaderboard_ranks(&mut board);
        board.into_iter().map(|e| (e.person_id, e.rank)).collect()
    }

    fn placed(rows: &[(&str, i64)]) -> Vec<(String, i64)> {
        rows.iter().map(|&(p, r)| (p.to_string(), r)).collect()
    }

    #[test]
    fn a_tie_on_badges_is_split_by_gold_then_silver_then_bronze() {
        assert_eq!(
            board(&[
                ("bronze", 8, [0, 2, 6], 100),
                ("silver", 8, [0, 3, 0], 100),
                ("gold", 8, [1, 0, 0], 100),
                ("more", 9, [0, 0, 0], 100),
            ]),
            placed(&[("more", 1), ("gold", 2), ("silver", 3), ("bronze", 4)])
        );
    }

    #[test]
    fn level_on_medals_shares_a_place_with_whoever_got_there_first_listed_first() {
        assert_eq!(
            board(&[
                ("later", 8, [1, 2, 3], 200),
                ("earlier", 8, [1, 2, 3], 100),
                ("behind", 8, [1, 2, 2], 50),
            ]),
            placed(&[("earlier", 1), ("later", 1), ("behind", 3)])
        );
    }

    #[test]
    fn distinct_counts_rank_in_order() {
        assert_eq!(ranks(&[9, 5, 2]), vec![1, 2, 3]);
    }

    #[test]
    fn ties_share_a_place_and_the_next_place_skips() {
        assert_eq!(ranks(&[7, 7, 4, 3, 3, 3, 1]), vec![1, 1, 3, 4, 4, 4, 7]);
    }

    #[test]
    fn everyone_tied_is_first() {
        assert_eq!(ranks(&[2, 2, 2]), vec![1, 1, 1]);
    }

    #[test]
    fn empty_board() {
        assert_eq!(ranks(&[]), Vec::<i64>::new());
    }
}
