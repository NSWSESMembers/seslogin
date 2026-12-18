//! Badges members earn from their attendance.

mod categories;
mod definitions;
mod evaluate;
mod present;
mod state;
#[cfg(test)]
mod tests;

pub use self::categories::teaching_category_ids;
pub use self::evaluate::{
    BadgeEvent, apply_away_distance, apply_event, apply_passport_check_in, award_if_missing,
    distance_km,
};
pub use self::present::{
    BadgeAward, BadgeProgress, TimedBadgeAward, awards_all_locations, awards_in_range,
    first_signin_badge_location_id, mark_awards_displayed, mark_awards_displayed_all_locations,
    progress_all_locations, progress_for_location, undisplayed_awards_all_locations,
    undisplayed_awards_for_location,
};
pub use self::state::{BadgeState, CourseProgress, LocationBadgeProgress, read_state, write_state};
