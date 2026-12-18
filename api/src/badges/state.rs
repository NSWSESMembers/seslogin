//! A member's stored badge progress.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::warn;

const COURSE_BLOCK_GAP_DAYS: i32 = 8 * 7;
const COURSE_BLOCK_SESSIONS: u64 = 5;

// `deny_unknown_fields` on the stored shapes: state with a field this build does not
// know (a newer build wrote it) must be refused, not read without it and then written
// back with it gone.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct BadgeState {
    pub locations: HashMap<String, LocationBadgeProgress>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct LocationBadgeProgress {
    pub check_in_count: u64,
    #[serde(default)]
    pub last_check_in_at: Option<u64>,
    pub away_check_in_count: u64,
    pub sign_out_count: u64,
    pub category_sign_out_counts: HashMap<String, u64>,
    #[serde(default)]
    pub category_sign_out_day_streaks: HashMap<String, u64>,
    #[serde(default)]
    pub category_sign_out_last_day_numbers: HashMap<String, i32>,
    pub awarded_badge_ids: Vec<String>,
    pub awarded_badge_times: HashMap<String, u64>,
    #[serde(default)]
    pub displayed_badge_ids: Vec<String>,
    /// Time on site, each sign-in capped at `MAX_COUNTED_SIGN_IN_SECONDS`.
    #[serde(default)]
    pub on_site_seconds: u64,
    #[serde(default)]
    pub weekend_check_in_count: u64,
    #[serde(default)]
    pub storm_water_course: CourseProgress,
}

/// Sessions of a course run as blocks of weekly nights. A gap of
/// `COURSE_BLOCK_GAP_DAYS` or more starts a new block, a new intake.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CourseProgress {
    pub last_day_number: Option<i32>,
    /// Days with a session in the current block.
    pub block_days: u64,
    /// Blocks that reached `COURSE_BLOCK_SESSIONS` days.
    pub blocks: u64,
}

impl CourseProgress {
    pub(super) fn record_session(&mut self, day_number: i32) {
        match self.last_day_number {
            Some(last) if last == day_number => return,
            Some(last) if day_number - last >= COURSE_BLOCK_GAP_DAYS => self.block_days = 0,
            _ => {}
        }
        self.last_day_number = Some(day_number);
        self.block_days = self.block_days.saturating_add(1);
        if self.block_days == COURSE_BLOCK_SESSIONS {
            self.blocks = self.blocks.saturating_add(1);
        }
    }
}

/// Parses a person's stored badge state (`Person.badge_state`). `None`, with a warning,
/// when it is not in a shape this build understands — corrupt, or written in a changed
/// format. A caller then leaves that member's badges alone: writing would replace what
/// is stored with a fresh state, losing it.
pub fn read_state(person_id: &str, stored: Option<&str>) -> Option<BadgeState> {
    let stored = match stored {
        None => return Some(BadgeState::default()),
        Some(s) if s.trim().is_empty() => return Some(BadgeState::default()),
        Some(s) => s,
    };
    match serde_json::from_str(stored) {
        Ok(state) => Some(state),
        Err(e) => {
            warn!("skipping badges for person {person_id}: unreadable badge state: {e}");
            None
        }
    }
}

/// The stored form of `state`, or `None` for an empty one, which is stored as no badge
/// state at all.
pub fn write_state(state: &BadgeState) -> Option<String> {
    if state.locations.is_empty() {
        return None;
    }
    // Plain maps, strings and integers: serialising cannot fail.
    Some(serde_json::to_string(state).expect("badge state serialises"))
}
