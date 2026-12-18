//! What to show for badge progress: awards, icons, and how far along the rest are.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::definitions::{
    BADGE_DEFINITIONS, BadgeDefinition, BadgeRule, FIRST_AWAY_SIGNIN_LOCATION_BADGE_PREFIX,
    FIRST_SIGNIN_LOCATION_BADGE_PREFIX, badge_definition_by_id,
};
use super::state::{BadgeState, LocationBadgeProgress};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BadgeAward {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tier: String,
    pub icon: String,
}

#[derive(Clone, Debug)]
pub struct TimedBadgeAward {
    pub badge: BadgeAward,
    pub awarded_at: u64,
}

#[derive(Clone, Debug)]
pub struct BadgeProgress {
    pub badge: BadgeAward,
    pub awarded_at: Option<u64>,
    pub earned: bool,
    pub source: String,
    /// Current progress toward `target`, for rules that track a countable
    /// metric (sign-in counts, category counts/streaks). `None` for rules
    /// with no meaningful running total (manual/nightly-awarded and
    /// fixed-date badges).
    pub current: Option<u64>,
    pub target: Option<u64>,
}

pub(super) fn first_signin_location_badge_id(location_id: &str) -> String {
    format!("{FIRST_SIGNIN_LOCATION_BADGE_PREFIX}{location_id}")
}

pub fn first_signin_badge_location_id(badge_id: &str) -> Option<&str> {
    badge_id
        .strip_prefix(FIRST_SIGNIN_LOCATION_BADGE_PREFIX)
        .or_else(|| badge_id.strip_prefix(FIRST_AWAY_SIGNIN_LOCATION_BADGE_PREFIX))
}

fn is_first_signin_location_badge_id(id: &str) -> bool {
    id.starts_with(FIRST_SIGNIN_LOCATION_BADGE_PREFIX)
        || id.starts_with(FIRST_AWAY_SIGNIN_LOCATION_BADGE_PREFIX)
}

pub(super) fn dynamic_badge_from_id(id: &str) -> Option<BadgeAward> {
    if !is_first_signin_location_badge_id(id) {
        return None;
    }

    Some(BadgeAward {
        id: id.to_string(),
        name: "New Ground".to_string(),
        description: "First sign-in at this location.".to_string(),
        tier: "Passport Stamps".to_string(),
        icon: "map".to_string(),
    })
}

fn badge_from_id(id: &str) -> Option<BadgeAward> {
    badge_definition_by_id(id)
        .map(badge_from_definition)
        .or_else(|| dynamic_badge_from_id(id))
}

fn badge_from_definition(definition: BadgeDefinition) -> BadgeAward {
    BadgeAward {
        id: definition.id.to_string(),
        name: definition.name.to_string(),
        description: definition.description.to_string(),
        tier: definition.tier.to_string(),
        icon: icon_for_definition(definition).to_string(),
    }
}

fn icon_for_definition(definition: BadgeDefinition) -> &'static str {
    match definition.id {
        "away-checkin-suitcase-stowaway" => "suitcase",
        "away-checkin-map-goblin" => "map",
        "away-checkin-road-comedian" => "car",
        "away-checkin-interstate-icon" => "airplane",
        "easter-forgot-my-password" => "boomerang",
        _ => match definition.tier {
            "starter" => "sparkles",
            "bronze" => "medal",
            "silver" => "trophy",
            "gold" => "crown",
            "wildcard" => "ghost",
            _ => "badge",
        },
    }
}

pub(super) fn award_from_definition(
    definition: BadgeDefinition,
    awarded_at: u64,
) -> TimedBadgeAward {
    TimedBadgeAward {
        badge: badge_from_definition(definition),
        awarded_at,
    }
}

fn source_for_definition(definition: BadgeDefinition) -> &'static str {
    match definition.rule {
        BadgeRule::Counter { .. } => "Attendance",
        BadgeRule::StormWaterCourseBlocks { .. } => "Training",
        BadgeRule::Manual => "Attendance",
        BadgeRule::CategorySignOut { category_id, .. } => match category_id {
            "Xu7e3YQO2L91" => "Storm",
            "LEnc4hCVnidW" => "Training",
            "JxJaXiWKdJOs" => "Training",
            "V4dyh0T2vjfd" => "Training",
            "KfSya4BaVcN5" => "Other",
            "MBaJJzYArrxi" => "Maintenance - Building/Land",
            "iP1cxp6Oygoc" => "Administration",
            "oOUqPfAMfMdv" => "myAvailability Usage",
            _ => "Other",
        },
        BadgeRule::CategorySignOutConsecutiveDays { category_id, .. } => match category_id {
            "Xu7e3YQO2L91" => "Storm",
            _ => "Other",
        },
        BadgeRule::CategorySignOutAny { source, .. } => {
            if source.starts_with("Training") || source.starts_with("Trainer") {
                "Training"
            } else {
                source
            }
        }
        BadgeRule::AwayCheckIn { .. } => "Away sign-in",
        BadgeRule::FixedDatePublicHolidaySignOut { .. }
        | BadgeRule::FridayThe13thSignOut
        | BadgeRule::AllRounder => "Attendance",
        BadgeRule::TrainThenTeach | BadgeRule::TeachingDisciplines { .. } => "Training",
        BadgeRule::DistinctLocations { .. } | BadgeRule::AwayDistance { .. } => "Away sign-in",
    }
}

fn source_for_badge_id(id: &str) -> &'static str {
    if is_first_signin_location_badge_id(id) {
        return "Attendance";
    }

    badge_definition_by_id(id)
        .map(source_for_definition)
        .unwrap_or("Other")
}

pub fn awards_all_locations(state: &BadgeState) -> Vec<TimedBadgeAward> {
    let mut awarded_at_by_badge_id: HashMap<&str, u64> = HashMap::new();

    for location_state in state.locations.values() {
        for (badge_id, awarded_at) in &location_state.awarded_badge_times {
            awarded_at_by_badge_id
                .entry(badge_id.as_str())
                .and_modify(|existing| {
                    if *awarded_at < *existing {
                        *existing = *awarded_at;
                    }
                })
                .or_insert(*awarded_at);
        }
    }

    let mut awards: Vec<TimedBadgeAward> = awarded_at_by_badge_id
        .into_iter()
        .filter_map(|(badge_id, awarded_at)| {
            let badge = badge_from_id(badge_id)?;
            Some(TimedBadgeAward { badge, awarded_at })
        })
        .collect();

    awards.sort_by_key(|a| a.awarded_at);
    awards
}

/// Current/target for rules that track a countable metric. Returns `None`
/// for rules with no meaningful running total (manual/nightly-awarded and
/// fixed-date badges), so the UI knows to fall back to a plain earned/locked
/// state instead of a progress bar.
fn progress_value(rule: BadgeRule, location_state: &LocationBadgeProgress) -> Option<(u64, u64)> {
    match rule {
        BadgeRule::Counter { metric, threshold } => Some((metric.value(location_state), threshold)),
        BadgeRule::StormWaterCourseBlocks { count } => {
            Some((location_state.storm_water_course.blocks, count))
        }
        BadgeRule::AwayCheckIn { threshold } => {
            Some((location_state.away_check_in_count, threshold))
        }
        BadgeRule::CategorySignOut {
            category_id,
            threshold,
        } => {
            let current = location_state
                .category_sign_out_counts
                .get(category_id)
                .copied()
                .unwrap_or(0);
            Some((current, threshold))
        }
        BadgeRule::CategorySignOutConsecutiveDays { category_id, days } => {
            let current = location_state
                .category_sign_out_day_streaks
                .get(category_id)
                .copied()
                .unwrap_or(0);
            Some((current, days))
        }
        BadgeRule::CategorySignOutAny {
            category_ids,
            threshold,
            ..
        } => {
            let current = category_ids
                .iter()
                .map(|id| {
                    location_state
                        .category_sign_out_counts
                        .get(*id)
                        .copied()
                        .unwrap_or(0)
                })
                .sum();
            Some((current, threshold))
        }
        // Person-wide rules: one location's counters can't say how far along they are.
        BadgeRule::Manual
        | BadgeRule::FixedDatePublicHolidaySignOut { .. }
        | BadgeRule::FridayThe13thSignOut
        | BadgeRule::TrainThenTeach
        | BadgeRule::TeachingDisciplines { .. }
        | BadgeRule::AllRounder
        | BadgeRule::DistinctLocations { .. }
        | BadgeRule::AwayDistance { .. } => None,
    }
}

pub fn progress_all_locations(state: &BadgeState) -> Vec<BadgeProgress> {
    let mut progress: Vec<BadgeProgress> = BADGE_DEFINITIONS
        .iter()
        .copied()
        .map(|definition| {
            let awarded_at = state
                .locations
                .values()
                .filter_map(|location_state| {
                    location_state
                        .awarded_badge_times
                        .get(definition.id)
                        .copied()
                })
                .min();

            // Show the best progress reached at any single location, since
            // these badges are earned per-location.
            let (current, target) = state
                .locations
                .values()
                .filter_map(|location_state| progress_value(definition.rule, location_state))
                .fold((None, None), |(best_current, _), (current, target)| {
                    let best_current = match best_current {
                        Some(existing) if existing >= current => Some(existing),
                        _ => Some(current),
                    };
                    (best_current, Some(target))
                });

            BadgeProgress {
                badge: badge_from_definition(definition),
                awarded_at,
                earned: awarded_at.is_some(),
                source: source_for_definition(definition).to_string(),
                current,
                target,
            }
        })
        .collect();

    let mut dynamic_awarded_at_by_badge_id: HashMap<&str, u64> = HashMap::new();
    for location_state in state.locations.values() {
        for (badge_id, awarded_at) in &location_state.awarded_badge_times {
            if badge_definition_by_id(badge_id).is_some() {
                continue;
            }

            dynamic_awarded_at_by_badge_id
                .entry(badge_id.as_str())
                .and_modify(|existing| {
                    if *awarded_at < *existing {
                        *existing = *awarded_at;
                    }
                })
                .or_insert(*awarded_at);
        }
    }

    let mut dynamic_progress: Vec<BadgeProgress> = dynamic_awarded_at_by_badge_id
        .into_iter()
        .filter_map(|(badge_id, awarded_at)| {
            let badge = badge_from_id(badge_id)?;
            Some(BadgeProgress {
                badge,
                awarded_at: Some(awarded_at),
                earned: true,
                source: source_for_badge_id(badge_id).to_string(),
                current: None,
                target: None,
            })
        })
        .collect();

    dynamic_progress.sort_by_key(|p| p.awarded_at.unwrap_or(u64::MAX));
    progress.extend(dynamic_progress);
    progress
}

pub fn progress_for_location(state: &BadgeState, location_id: &str) -> Vec<BadgeProgress> {
    let awarded_times = state
        .locations
        .get(location_id)
        .map(|s| &s.awarded_badge_times);

    let location_state = state.locations.get(location_id);

    let mut progress: Vec<BadgeProgress> = BADGE_DEFINITIONS
        .iter()
        .copied()
        .map(|definition| {
            let awarded_at = awarded_times.and_then(|times| times.get(definition.id).copied());
            let (current, target) = location_state
                .and_then(|location_state| progress_value(definition.rule, location_state))
                .map_or((None, None), |(current, target)| {
                    (Some(current), Some(target))
                });

            BadgeProgress {
                badge: badge_from_definition(definition),
                earned: awarded_at.is_some(),
                awarded_at,
                source: source_for_definition(definition).to_string(),
                current,
                target,
            }
        })
        .collect();

    if let Some(times) = awarded_times {
        let mut dynamic_progress: Vec<BadgeProgress> = times
            .iter()
            .filter_map(|(badge_id, awarded_at)| {
                if badge_definition_by_id(badge_id).is_some() {
                    return None;
                }

                let badge = badge_from_id(badge_id)?;
                Some(BadgeProgress {
                    badge,
                    awarded_at: Some(*awarded_at),
                    earned: true,
                    source: source_for_badge_id(badge_id).to_string(),
                    current: None,
                    target: None,
                })
            })
            .collect();

        dynamic_progress.sort_by_key(|p| p.awarded_at.unwrap_or(u64::MAX));
        progress.extend(dynamic_progress);
    }

    progress
}

pub fn awards_in_range(
    state: &BadgeState,
    location_id: &str,
    start_ts: u64,
    end_ts: u64,
) -> Vec<TimedBadgeAward> {
    let Some(location_state) = state.locations.get(location_id) else {
        return vec![];
    };

    let mut awards: Vec<TimedBadgeAward> = location_state
        .awarded_badge_times
        .iter()
        .filter_map(|(badge_id, awarded_at)| {
            if *awarded_at < start_ts || *awarded_at > end_ts {
                return None;
            }

            let badge = badge_from_id(badge_id)?;
            Some(TimedBadgeAward {
                badge,
                awarded_at: *awarded_at,
            })
        })
        .collect();

    awards.sort_by_key(|a| a.awarded_at);
    awards
}

pub fn undisplayed_awards_for_location(
    state: &BadgeState,
    location_id: &str,
) -> Vec<TimedBadgeAward> {
    let Some(location_state) = state.locations.get(location_id) else {
        return vec![];
    };

    let mut awards: Vec<TimedBadgeAward> = location_state
        .awarded_badge_times
        .iter()
        .filter_map(|(badge_id, awarded_at)| {
            if location_state
                .displayed_badge_ids
                .iter()
                .any(|displayed_id| displayed_id == badge_id)
            {
                return None;
            }

            let badge = badge_from_id(badge_id)?;
            Some(TimedBadgeAward {
                badge,
                awarded_at: *awarded_at,
            })
        })
        .collect();

    awards.sort_by_key(|a| a.awarded_at);
    awards
}

/// Undisplayed awards for the person as a whole (badges are global to the person, not
/// scoped to a location — see `awards_all_locations`). A badge_id counts as already
/// displayed if it's marked displayed in *any* location bucket, and is deduped to a
/// single entry (earliest `awarded_at`) even if independently triggered in more than
/// one location's progress counters.
///
/// Used to surface badges earned while at a location that had gamification disabled,
/// once the person is next somewhere it's enabled.
pub fn undisplayed_awards_all_locations(state: &BadgeState) -> Vec<TimedBadgeAward> {
    let mut earliest_awarded_at: HashMap<&str, u64> = HashMap::new();
    let mut displayed_anywhere: std::collections::HashSet<&str> = std::collections::HashSet::new();

    for location_state in state.locations.values() {
        for (badge_id, awarded_at) in &location_state.awarded_badge_times {
            earliest_awarded_at
                .entry(badge_id.as_str())
                .and_modify(|existing| {
                    if *awarded_at < *existing {
                        *existing = *awarded_at;
                    }
                })
                .or_insert(*awarded_at);
        }
        displayed_anywhere.extend(
            location_state
                .displayed_badge_ids
                .iter()
                .map(String::as_str),
        );
    }

    let mut awards: Vec<TimedBadgeAward> = earliest_awarded_at
        .into_iter()
        .filter(|(badge_id, _)| !displayed_anywhere.contains(badge_id))
        .filter_map(|(badge_id, awarded_at)| {
            let badge = badge_from_id(badge_id)?;
            Some(TimedBadgeAward { badge, awarded_at })
        })
        .collect();

    awards.sort_by_key(|a| a.awarded_at);
    awards
}

pub fn mark_awards_displayed(state: &mut BadgeState, location_id: &str, badge_ids: &[String]) {
    if badge_ids.is_empty() {
        return;
    }

    let location_state = state.locations.entry(location_id.to_string()).or_default();
    for badge_id in badge_ids {
        if !location_state
            .displayed_badge_ids
            .iter()
            .any(|displayed_id| displayed_id == badge_id)
        {
            location_state.displayed_badge_ids.push(badge_id.clone());
        }
    }
}

/// Marks badges displayed for the person globally: every location bucket that has the
/// badge_id awarded gets it added to `displayed_badge_ids`, so it can't resurface later
/// just because a different location's counters independently trip the same badge.
pub fn mark_awards_displayed_all_locations(state: &mut BadgeState, badge_ids: &[String]) {
    if badge_ids.is_empty() {
        return;
    }

    for location_state in state.locations.values_mut() {
        for badge_id in badge_ids {
            if location_state.awarded_badge_times.contains_key(badge_id)
                && !location_state
                    .displayed_badge_ids
                    .iter()
                    .any(|displayed_id| displayed_id == badge_id)
            {
                location_state.displayed_badge_ids.push(badge_id.clone());
            }
        }
    }
}
