//! Applying sign-ins and sign-outs to badge progress, and awarding what they earn.

use chrono::Datelike;

use super::categories::{
    ADMIN_OR_MAINTENANCE_CATEGORY_IDS, ALL_TRAINING_CATEGORY_IDS, COMMUNITY_ED_MEDIA_CATEGORY_IDS,
    OPERATIONAL_CATEGORY_IDS, TEACHING_DISCIPLINES, TRAINING_STORM_WATER_CATEGORY_IDS,
};
use super::definitions::{BADGE_DEFINITIONS, BadgeDefinition, BadgeRule, badge_definition_by_id};
use super::present::{
    BadgeAward, award_from_definition, dynamic_badge_from_id, first_signin_location_badge_id,
};
use super::state::{BadgeState, LocationBadgeProgress};

#[derive(Clone, Debug)]
pub enum BadgeEvent {
    CheckIn,
    SignOut,
    /// A sign-out to a virtual category. It counts only towards badges for its own
    /// category (the myAvailability ones), never towards sign-in or sign-out totals,
    /// streaks, holidays or easter eggs, and has no sign-in half.
    VirtualSignOut,
}

pub(super) const SIX_MONTHS_SECONDS: u64 = 60 * 60 * 24 * 30 * 6;

/// Longer sign-ins are almost always forgotten sign-outs, so only this much of one
/// counts towards hours.
const MAX_COUNTED_SIGN_IN_SECONDS: u64 = 12 * 60 * 60;

pub fn award_if_missing(
    state: &mut BadgeState,
    location_id: &str,
    badge_id: &str,
    now_sec: u64,
) -> Option<BadgeAward> {
    let definition = badge_definition_by_id(badge_id)?;
    let location_state = state.locations.entry(location_id.to_string()).or_default();
    if location_state
        .awarded_badge_ids
        .iter()
        .any(|id| id == definition.id)
    {
        return None;
    }

    location_state
        .awarded_badge_ids
        .push(definition.id.to_string());
    location_state
        .awarded_badge_times
        .insert(definition.id.to_string(), now_sec);

    Some(award_from_definition(definition, now_sec).badge)
}

/// New Ground, the passport stamp for a first sign-in at `location_id`, unless the
/// member already holds it there.
fn award_new_ground(
    location_state: &mut LocationBadgeProgress,
    location_id: &str,
    now_sec: u64,
) -> Option<BadgeAward> {
    let badge_id = first_signin_location_badge_id(location_id);
    if location_state
        .awarded_badge_ids
        .iter()
        .any(|id| id == &badge_id)
    {
        return None;
    }
    location_state.awarded_badge_ids.push(badge_id.clone());
    location_state
        .awarded_badge_times
        .insert(badge_id.clone(), now_sec);
    dynamic_badge_from_id(&badge_id)
}

/// Credit a sign-in at a unit that is not taking part in badges, by a member visiting
/// from one that is, towards the passport stamps: New Ground for a first sign-in
/// there, and the unit counting towards Hat Trick and Unit Hopper (which count the units
/// with a sign-in). Only the sign-in count is kept for the unit; nothing else a sign-in
/// feeds (away and weekend counts, easter eggs, the last sign-in time) is touched, so no
/// other badge is earned there, bar the distance badges, which the caller credits with
/// `apply_away_distance` as for any visit. If the unit later switches badges on, its own counters
/// carry on from these sign-ins.
pub fn apply_passport_check_in(
    state: &mut BadgeState,
    location_id: &str,
    now_sec: u64,
) -> Vec<BadgeAward> {
    let location_state = state.locations.entry(location_id.to_string()).or_default();
    location_state.check_in_count = location_state.check_in_count.saturating_add(1);
    let mut awarded = Vec::new();
    if location_state.check_in_count == 1 {
        awarded.extend(award_new_ground(location_state, location_id, now_sec));
    }
    // On a sign-in, the only person-wide rule that can fire is the distinct-units one.
    awarded.extend(award_person_wide_badges(
        state,
        location_id,
        &BadgeEvent::CheckIn,
        None,
        now_sec,
    ));
    awarded
}

pub fn apply_event(
    state: &mut BadgeState,
    location_id: &str,
    event: BadgeEvent,
    now_sec: u64,
    is_visiting: bool,
    sign_out_category_id: Option<&str>,
    sign_out_times: Option<(u64, u64)>,
) -> Vec<BadgeAward> {
    let location_state = state.locations.entry(location_id.to_string()).or_default();
    let mut awarded = Vec::new();

    match event {
        BadgeEvent::CheckIn => {
            let previous_check_in_at = location_state.last_check_in_at;
            location_state.check_in_count = location_state.check_in_count.saturating_add(1);
            location_state.last_check_in_at = Some(now_sec);
            if location_state.check_in_count == 1 {
                awarded.extend(award_new_ground(location_state, location_id, now_sec));
            }

            if is_visiting {
                location_state.away_check_in_count =
                    location_state.away_check_in_count.saturating_add(1);
            }
            if is_sydney_weekend(now_sec) {
                location_state.weekend_check_in_count =
                    location_state.weekend_check_in_count.saturating_add(1);
            }

            maybe_award_check_in_easter_eggs(
                location_state,
                previous_check_in_at,
                now_sec,
                &mut awarded,
            );
        }
        BadgeEvent::SignOut | BadgeEvent::VirtualSignOut => {
            if matches!(event, BadgeEvent::SignOut) {
                location_state.sign_out_count = location_state.sign_out_count.saturating_add(1);
                if let Some((start_sec, end_sec)) = sign_out_times {
                    let counted = end_sec
                        .saturating_sub(start_sec)
                        .min(MAX_COUNTED_SIGN_IN_SECONDS);
                    location_state.on_site_seconds =
                        location_state.on_site_seconds.saturating_add(counted);
                }
                if sign_out_category_id
                    .is_some_and(|id| TRAINING_STORM_WATER_CATEGORY_IDS.contains(&id))
                    && let Some(day_number) = local_sydney_day_number(now_sec)
                {
                    location_state.storm_water_course.record_session(day_number);
                }
            }
            if let Some(category_id) = sign_out_category_id {
                let count = location_state
                    .category_sign_out_counts
                    .entry(category_id.to_string())
                    .or_insert(0);
                *count = count.saturating_add(1);

                if let Some(day_number) = local_sydney_day_number(now_sec) {
                    let category_key = category_id.to_string();
                    let previous_day = location_state
                        .category_sign_out_last_day_numbers
                        .get(&category_key)
                        .copied();

                    let streak = location_state
                        .category_sign_out_day_streaks
                        .entry(category_key.clone())
                        .or_insert(0);

                    match previous_day {
                        Some(prev) if prev == day_number => {
                            if *streak == 0 {
                                *streak = 1;
                            }
                        }
                        Some(prev) if day_number == prev + 1 => {
                            *streak = streak.saturating_add(1);
                        }
                        _ => {
                            *streak = 1;
                        }
                    }

                    location_state
                        .category_sign_out_last_day_numbers
                        .insert(category_key, day_number);
                }
            }
        }
    }

    let is_sign_out = matches!(event, BadgeEvent::SignOut | BadgeEvent::VirtualSignOut);
    for definition in BADGE_DEFINITIONS.iter().copied() {
        if location_state
            .awarded_badge_ids
            .iter()
            .any(|id| id == definition.id)
        {
            continue;
        }
        let is_category_rule = matches!(
            definition.rule,
            BadgeRule::CategorySignOut { .. }
                | BadgeRule::CategorySignOutConsecutiveDays { .. }
                | BadgeRule::CategorySignOutAny { .. }
        );
        if matches!(event, BadgeEvent::VirtualSignOut) && !is_category_rule {
            continue;
        }

        let should_award = match definition.rule {
            BadgeRule::Counter { metric, threshold } => metric.value(location_state) >= threshold,
            BadgeRule::StormWaterCourseBlocks { count } => {
                location_state.storm_water_course.blocks >= count
            }
            BadgeRule::CategorySignOut {
                category_id,
                threshold,
            } => {
                if is_sign_out && sign_out_category_id == Some(category_id) {
                    location_state
                        .category_sign_out_counts
                        .get(category_id)
                        .copied()
                        .unwrap_or(0)
                        >= threshold
                } else {
                    false
                }
            }
            BadgeRule::CategorySignOutConsecutiveDays { category_id, days } => {
                if is_sign_out && sign_out_category_id == Some(category_id) {
                    location_state
                        .category_sign_out_day_streaks
                        .get(category_id)
                        .copied()
                        .unwrap_or(0)
                        >= days
                } else {
                    false
                }
            }
            BadgeRule::CategorySignOutAny {
                category_ids,
                threshold,
                ..
            } => {
                if is_sign_out && sign_out_category_id.is_some_and(|id| category_ids.contains(&id))
                {
                    category_ids
                        .iter()
                        .map(|id| {
                            location_state
                                .category_sign_out_counts
                                .get(*id)
                                .copied()
                                .unwrap_or(0)
                        })
                        .sum::<u64>()
                        >= threshold
                } else {
                    false
                }
            }
            // Manual badges are awarded elsewhere; the person-wide ones after this loop.
            BadgeRule::Manual
            | BadgeRule::TrainThenTeach
            | BadgeRule::TeachingDisciplines { .. }
            | BadgeRule::AllRounder
            | BadgeRule::DistinctLocations { .. }
            | BadgeRule::AwayDistance { .. } => false,
            BadgeRule::AwayCheckIn { threshold } => {
                matches!(event, BadgeEvent::CheckIn)
                    && is_visiting
                    && location_state.away_check_in_count >= threshold
            }
            BadgeRule::FixedDatePublicHolidaySignOut { month, day } => {
                matches!(event, BadgeEvent::SignOut)
                    && is_fixed_month_day_public_holiday(now_sec, month, day)
            }
            BadgeRule::FridayThe13thSignOut => {
                matches!(event, BadgeEvent::SignOut) && is_friday_the_13th(now_sec)
            }
        };

        if !should_award {
            continue;
        }

        location_state
            .awarded_badge_ids
            .push(definition.id.to_string());
        location_state
            .awarded_badge_times
            .insert(definition.id.to_string(), now_sec);
        awarded.push(award_from_definition(definition, now_sec).badge);
    }

    if let (BadgeEvent::SignOut, Some((start_sec, end_sec))) = (&event, sign_out_times) {
        maybe_award_sign_out_easter_eggs(location_state, start_sec, end_sec, now_sec, &mut awarded);
    }

    if !matches!(event, BadgeEvent::VirtualSignOut) {
        award_person_wide_badges(state, location_id, &event, sign_out_category_id, now_sec)
            .into_iter()
            .for_each(|badge| awarded.push(badge));
    }

    awarded
}

/// Great-circle distance in kilometres between two (latitude, longitude) points.
pub fn distance_km(from: (f64, f64), to: (f64, f64)) -> f64 {
    const EARTH_RADIUS_KM: f64 = 6371.0;
    let (lat1, lon1) = (from.0.to_radians(), from.1.to_radians());
    let (lat2, lon2) = (to.0.to_radians(), to.1.to_radians());
    let a = ((lat2 - lat1) / 2.0).sin().powi(2)
        + lat1.cos() * lat2.cos() * ((lon2 - lon1) / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_KM * a.sqrt().asin()
}

/// Credit an away sign-in at `location_id`, `distance_km` from the nearest of the member's units,
/// towards the distance badges. Kept apart from `apply_event` because only callers
/// that know both locations' coordinates can work the distance out; one that can't
/// simply doesn't call it. Each badge is awarded once per member.
pub fn apply_away_distance(
    state: &mut BadgeState,
    location_id: &str,
    distance_km: f64,
    now_sec: u64,
) -> Vec<BadgeAward> {
    let earned: Vec<BadgeDefinition> = BADGE_DEFINITIONS
        .iter()
        .copied()
        .filter(|definition| match definition.rule {
            BadgeRule::AwayDistance { km } => distance_km >= f64::from(km),
            _ => false,
        })
        .filter(|definition| {
            !state.locations.values().any(|location_state| {
                location_state
                    .awarded_badge_ids
                    .iter()
                    .any(|id| id == definition.id)
            })
        })
        .collect();

    let location_state = state.locations.entry(location_id.to_string()).or_default();
    earned
        .into_iter()
        .map(|definition| {
            location_state
                .awarded_badge_ids
                .push(definition.id.to_string());
            location_state
                .awarded_badge_times
                .insert(definition.id.to_string(), now_sec);
            award_from_definition(definition, now_sec).badge
        })
        .collect()
}

/// Badges whose rules look at all of a person's location buckets, not just the one
/// this event is in. Each is awarded once per person, into this event's bucket.
fn award_person_wide_badges(
    state: &mut BadgeState,
    location_id: &str,
    event: &BadgeEvent,
    sign_out_category_id: Option<&str>,
    now_sec: u64,
) -> Vec<BadgeAward> {
    let signed_out_to = |category_ids: &[&str]| {
        state.locations.values().any(|location_state| {
            category_ids.iter().any(|id| {
                location_state
                    .category_sign_out_counts
                    .get(*id)
                    .is_some_and(|count| *count > 0)
            })
        })
    };

    let mut earned = Vec::new();
    for definition in BADGE_DEFINITIONS.iter().copied() {
        let qualifies = match definition.rule {
            BadgeRule::TrainThenTeach => {
                matches!(event, BadgeEvent::SignOut)
                    && sign_out_category_id.is_some_and(|category_id| {
                        TEACHING_DISCIPLINES.iter().any(|discipline| {
                            discipline.teaching.contains(&category_id)
                                && signed_out_to(discipline.training)
                        })
                    })
            }
            BadgeRule::TeachingDisciplines { count } => {
                matches!(event, BadgeEvent::SignOut)
                    && TEACHING_DISCIPLINES
                        .iter()
                        .filter(|discipline| signed_out_to(discipline.teaching))
                        .count()
                        >= count
            }
            BadgeRule::AllRounder => {
                matches!(event, BadgeEvent::SignOut)
                    && [
                        ALL_TRAINING_CATEGORY_IDS,
                        OPERATIONAL_CATEGORY_IDS,
                        COMMUNITY_ED_MEDIA_CATEGORY_IDS,
                        ADMIN_OR_MAINTENANCE_CATEGORY_IDS,
                    ]
                    .iter()
                    .all(|group| signed_out_to(group))
            }
            BadgeRule::DistinctLocations { count } => {
                matches!(event, BadgeEvent::CheckIn)
                    && state
                        .locations
                        .values()
                        .filter(|location_state| location_state.check_in_count > 0)
                        .count()
                        >= count
            }
            _ => false,
        };
        let held = state.locations.values().any(|location_state| {
            location_state
                .awarded_badge_ids
                .iter()
                .any(|id| id == definition.id)
        });
        if qualifies && !held {
            earned.push(definition);
        }
    }

    let location_state = state.locations.entry(location_id.to_string()).or_default();
    earned
        .into_iter()
        .map(|definition| {
            location_state
                .awarded_badge_ids
                .push(definition.id.to_string());
            location_state
                .awarded_badge_times
                .insert(definition.id.to_string(), now_sec);
            award_from_definition(definition, now_sec).badge
        })
        .collect()
}

fn is_sydney_weekend(timestamp_sec: u64) -> bool {
    let Some(dt) = chrono::DateTime::from_timestamp(timestamp_sec as i64, 0) else {
        return false;
    };
    matches!(
        dt.with_timezone(&chrono_tz::Australia::Sydney).weekday(),
        chrono::Weekday::Sat | chrono::Weekday::Sun
    )
}

fn local_sydney_day_number(timestamp_sec: u64) -> Option<i32> {
    let dt = chrono::DateTime::from_timestamp(timestamp_sec as i64, 0)?;
    let local_date = dt.with_timezone(&chrono_tz::Australia::Sydney).date_naive();
    Some(chrono::Datelike::num_days_from_ce(&local_date))
}

fn is_fixed_month_day_public_holiday(timestamp_sec: u64, month: u32, day: u32) -> bool {
    let Some(dt) = chrono::DateTime::from_timestamp(timestamp_sec as i64, 0) else {
        return false;
    };
    let local_date = dt.with_timezone(&chrono_tz::Australia::Sydney).date_naive();
    local_date.month() == month && local_date.day() == day
}

fn is_friday_the_13th(timestamp_sec: u64) -> bool {
    let Some(dt) = chrono::DateTime::from_timestamp(timestamp_sec as i64, 0) else {
        return false;
    };
    let local_date = dt.with_timezone(&chrono_tz::Australia::Sydney).date_naive();
    local_date.day() == 13 && local_date.weekday() == chrono::Weekday::Fri
}

fn maybe_award_sign_out_easter_eggs(
    location_state: &mut LocationBadgeProgress,
    start_sec: u64,
    end_sec: u64,
    now_sec: u64,
    awarded: &mut Vec<BadgeAward>,
) {
    let duration_sec = end_sec.saturating_sub(start_sec);
    if duration_sec < 5 * 60
        && let Some(definition) = badge_definition_by_id("easter-just-five-minutes")
        && !location_state
            .awarded_badge_ids
            .iter()
            .any(|id| id == definition.id)
    {
        location_state
            .awarded_badge_ids
            .push(definition.id.to_string());
        location_state
            .awarded_badge_times
            .insert(definition.id.to_string(), now_sec);
        awarded.push(award_from_definition(definition, now_sec).badge);
    }

    // Up to a day: anything longer is a sign-out that was forgotten, not a shift.
    if (12 * 60 * 60..=24 * 60 * 60).contains(&duration_sec)
        && let Some(definition) = badge_definition_by_id("easter-iron-shift")
        && !location_state
            .awarded_badge_ids
            .iter()
            .any(|id| id == definition.id)
    {
        location_state
            .awarded_badge_ids
            .push(definition.id.to_string());
        location_state
            .awarded_badge_times
            .insert(definition.id.to_string(), now_sec);
        awarded.push(award_from_definition(definition, now_sec).badge);
    }

    let Some(start_dt) = chrono::DateTime::from_timestamp(start_sec as i64, 0) else {
        return;
    };
    let Some(end_dt) = chrono::DateTime::from_timestamp(end_sec as i64, 0) else {
        return;
    };
    let start_local = start_dt.with_timezone(&chrono_tz::Australia::Sydney);
    let end_local = end_dt.with_timezone(&chrono_tz::Australia::Sydney);
    if end_local.date_naive() > start_local.date_naive()
        && let Some(definition) = badge_definition_by_id("easter-midnight-oil")
        && !location_state
            .awarded_badge_ids
            .iter()
            .any(|id| id == definition.id)
    {
        location_state
            .awarded_badge_ids
            .push(definition.id.to_string());
        location_state
            .awarded_badge_times
            .insert(definition.id.to_string(), now_sec);
        awarded.push(award_from_definition(definition, now_sec).badge);
    }
}

fn maybe_award_check_in_easter_eggs(
    location_state: &mut LocationBadgeProgress,
    previous_check_in_at: Option<u64>,
    now_sec: u64,
    awarded: &mut Vec<BadgeAward>,
) {
    let Some(previous_check_in_at) = previous_check_in_at else {
        return;
    };

    let elapsed = now_sec.saturating_sub(previous_check_in_at);
    if elapsed >= SIX_MONTHS_SECONDS
        && let Some(definition) = badge_definition_by_id("easter-forgot-my-password")
        && !location_state
            .awarded_badge_ids
            .iter()
            .any(|id| id == definition.id)
    {
        location_state
            .awarded_badge_ids
            .push(definition.id.to_string());
        location_state
            .awarded_badge_times
            .insert(definition.id.to_string(), now_sec);
        awarded.push(award_from_definition(definition, now_sec).badge);
    }
}
