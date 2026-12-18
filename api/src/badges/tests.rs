use chrono::TimeZone;

use super::categories::SUPPORT_ROLES_CATEGORY_IDS;
use super::definitions::{BADGE_DEFINITIONS, badge_definition_by_id};
use super::evaluate::{
    BadgeEvent, SIX_MONTHS_SECONDS, apply_away_distance, apply_event, apply_passport_check_in,
    award_if_missing, distance_km,
};
use super::present::{
    BadgeAward, awards_in_range, first_signin_location_badge_id, mark_awards_displayed,
    mark_awards_displayed_all_locations, progress_all_locations, progress_for_location,
    undisplayed_awards_all_locations, undisplayed_awards_for_location,
};
use super::state::{BadgeState, read_state};

#[test]
fn counter_badges_award_at_threshold() {
    let mut state = BadgeState::default();
    let location_id = "loc-1";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1000,
        false,
        None,
        None,
    );
    assert_eq!(first.len(), 2);
    assert!(first.iter().any(|badge| badge.id == "first-steps"));
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "first-signin-location-loc-1")
    );

    let second = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1001,
        false,
        None,
        None,
    );
    assert!(second.is_empty());

    let third = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1002,
        false,
        None,
        None,
    );
    assert!(third.is_empty());

    let fourth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1003,
        false,
        None,
        None,
    );
    assert!(fourth.is_empty());

    let fifth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1004,
        false,
        None,
        None,
    );
    assert_eq!(fifth.len(), 1);
    assert_eq!(fifth[0].id, "checkin-momentum-builder");
}

#[test]
fn manual_award_is_idempotent() {
    let mut state = BadgeState::default();
    let location_id = "loc-2";

    let first = award_if_missing(&mut state, location_id, "four-week-rhythm", 2000);
    assert!(first.is_some());

    let second = award_if_missing(&mut state, location_id, "four-week-rhythm", 3000);
    assert!(second.is_none());
}

#[test]
fn awards_range_filters_by_timestamp() {
    let mut state = BadgeState::default();
    let location_id = "loc-3";

    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        10,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        20,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        30,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        40,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        50,
        false,
        None,
        None,
    );

    let in_range = awards_in_range(&state, location_id, 45, 60);
    assert_eq!(in_range.len(), 1);
    assert_eq!(in_range[0].badge.id, "checkin-momentum-builder");
}

#[test]
fn category_badge_awards_on_matching_sign_out_category() {
    let mut state = BadgeState::default();
    let location_id = "loc-4";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        500,
        false,
        Some("JxJaXiWKdJOs"),
        None,
    );
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "training-job-ready-hired-vibe")
    );

    let second = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        501,
        false,
        Some("JxJaXiWKdJOs"),
        None,
    );
    assert!(
        !second
            .iter()
            .any(|badge| badge.id == "training-job-ready-role-model")
    );
}

#[test]
fn category_badge_does_not_award_for_other_categories() {
    let mut state = BadgeState::default();
    let location_id = "loc-5";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        600,
        false,
        Some("Xu7e3YQO2L91"),
        None,
    );
    assert!(
        !first
            .iter()
            .any(|badge| badge.id == "trainer-storm-water-splash-class")
    );

    let second = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        601,
        false,
        Some("iDmbliqZlKMw"),
        None,
    );
    assert!(
        second
            .iter()
            .any(|badge| badge.id == "trainer-storm-water-splash-class")
    );
}

#[test]
fn splash_class_counts_the_ground_and_heights_trainer_categories() {
    for category_id in ["diTqk82vnZxc", "oqYjg2M9LKEl"] {
        let mut state = BadgeState::default();
        let awarded = apply_event(
            &mut state,
            "loc-splash",
            BadgeEvent::SignOut,
            600,
            false,
            Some(category_id),
            None,
        );
        let splash_class = awarded
            .iter()
            .find(|badge| badge.id == "trainer-storm-water-splash-class")
            .unwrap();
        assert_eq!(splash_class.name, "Splash Class");
    }
}

fn sign_outs(
    state: &mut BadgeState,
    location_id: &str,
    category_ids: &[&str],
    count: u64,
) -> Vec<String> {
    let mut awarded = Vec::new();
    for i in 0..count {
        let category_id = category_ids[i as usize % category_ids.len()];
        awarded.extend(
            apply_event(
                state,
                location_id,
                BadgeEvent::SignOut,
                10_000 + i,
                false,
                Some(category_id),
                None,
            )
            .into_iter()
            .map(|badge| badge.id),
        );
    }
    awarded
}

#[test]
fn storm_water_training_ladder_follows_the_course_across_old_and_split_categories() {
    let mut state = BadgeState::default();
    let mixed = ["wXd1O7sNLChh", "a4nhHUkrXFEH", "cQ8raY24VoPt"];

    let first = sign_outs(&mut state, "loc-sw", &mixed, 1);
    assert!(first.contains(&"training-storm-water-ladder-up".to_string()));
    let to_seven = sign_outs(&mut state, "loc-sw", &mixed, 6);
    assert!(!to_seven.contains(&"training-storm-water-halfway-up".to_string()));
    let eighth = sign_outs(&mut state, "loc-sw", &mixed, 1);
    assert!(eighth.contains(&"training-storm-water-halfway-up".to_string()));
    let to_fifteen = sign_outs(&mut state, "loc-sw", &mixed, 7);
    assert!(to_fifteen.contains(&"training-storm-water-tarp-tamer".to_string()));
}

#[test]
fn support_roles_ladder_counts_every_support_role() {
    let mut state = BadgeState::default();
    let awarded = sign_outs(&mut state, "loc-support", SUPPORT_ROLES_CATEGORY_IDS, 50);
    for id in [
        "support-roles-extra-hands",
        "support-roles-right-behind-you",
        "support-roles-agency-ally",
        "support-roles-combined-ops",
    ] {
        assert!(awarded.contains(&id.to_string()), "{id} not awarded");
    }
    assert!(!awarded.contains(&"combat-roles-storm-eye-opener".to_string()));
}

#[test]
fn trainer_ladder_counts_trainer_assessor_and_workshop_trainer_sign_outs() {
    let mut state = BadgeState::default();
    // Trainer - PIARO, Assessor - First Aid, Workshop - Trainer - RCR.
    let mixed = ["qgs9Xs1hSTDL", "obMaRo09LtmW", "F7qbkbbWPQF7"];
    let nine = sign_outs(&mut state, "loc-trainer", &mixed, 9);
    assert!(!nine.contains(&"trainer-whiteboard-warrior".to_string()));
    let rest = sign_outs(&mut state, "loc-trainer", &mixed, 91);
    for id in [
        "trainer-whiteboard-warrior",
        "trainer-chalk-dust",
        "trainer-head-of-class",
    ] {
        assert!(rest.contains(&id.to_string()), "{id} not awarded");
    }
    // Teaching a workshop is not attending one.
    assert!(!nine.contains(&"workshop-kickoff".to_string()));
}

#[test]
fn first_time_training_badges_award_on_their_own_category() {
    for (category_id, badge_id) in [
        ("mbkLfxuoDyzT", "training-first-aid-patch-job"),
        ("aW7d1yFParRV", "training-chain-saw-cut-above"),
        ("zBlDlNOZ82zS", "training-drive-behind-the-wheel"),
        ("yvw0CgIIwxcv", "training-land-search-line-search"),
        ("Sam5VHGJHiK9", "training-flood-rescue-making-waves"),
        ("Na5anfu2SjxY", "training-flood-rescue-making-waves"),
        ("aMNwgsYk8hwA", "training-flood-rescue-making-waves"),
        ("HLdLk5jkxtns", "training-rcr-jaws-ready"),
        ("RX2bfpU6ppvV", "training-aiims-chain-of-command"),
        ("ttkcxzz4zoSb", "training-vr-going-vertical"),
        ("62ps1a9wv19I", "training-map-nav-true-north"),
    ] {
        let mut state = BadgeState::default();
        let awarded = sign_outs(&mut state, "loc-first", &[category_id], 1);
        assert!(
            awarded.contains(&badge_id.to_string()),
            "{badge_id} not awarded for category {category_id}"
        );
    }
}

#[test]
fn sign_in_milestones_award_at_100_250_and_1000() {
    let mut state = BadgeState::default();
    let mut earned_at = std::collections::HashMap::new();
    for i in 1..=1000_u64 {
        for badge in apply_event(
            &mut state,
            "loc-milestones",
            BadgeEvent::CheckIn,
            i,
            false,
            None,
            None,
        ) {
            earned_at.insert(badge.id, i);
        }
    }
    assert_eq!(earned_at.get("checkin-century-mark"), Some(&100));
    assert_eq!(earned_at.get("checkin-quarter-thousand"), Some(&250));
    assert_eq!(earned_at.get("legacy-legend"), Some(&500));
    assert_eq!(earned_at.get("checkin-thousand-club"), Some(&1000));
}

fn sydney(y: i32, m: u32, d: u32, h: u32) -> u64 {
    chrono_tz::Australia::Sydney
        .with_ymd_and_hms(y, m, d, h, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64
}

fn sign_out_at(timestamp: u64) -> Vec<String> {
    let mut state = BadgeState::default();
    apply_event(
        &mut state,
        "loc-dates",
        BadgeEvent::SignOut,
        timestamp,
        false,
        Some("KfSya4BaVcN5"),
        None,
    )
    .into_iter()
    .map(|badge| badge.id)
    .collect()
}

#[test]
fn date_easter_eggs_award_on_their_sydney_day_only() {
    for (timestamp, badge_id) in [
        (sydney(2026, 10, 31, 20), "easter-spooky-shift"),
        (sydney(2026, 12, 31, 21), "easter-countdown-crew"),
        (sydney(2028, 2, 29, 19), "easter-leap-of-faith"),
        // 13 November 2026 is a Friday.
        (sydney(2026, 11, 13, 19), "easter-unlucky-for-some"),
    ] {
        assert!(
            sign_out_at(timestamp).contains(&badge_id.to_string()),
            "{badge_id}"
        );
        let day_after = timestamp + 24 * 60 * 60;
        assert!(
            !sign_out_at(day_after).contains(&badge_id.to_string()),
            "{badge_id}"
        );
    }
    // A 13th that isn't a Friday (Tuesday 13 October 2026).
    assert!(
        !sign_out_at(sydney(2026, 10, 13, 19)).contains(&"easter-unlucky-for-some".to_string())
    );
    // Signing out after midnight on New Year's Eve is New Year's Day.
    let after_midnight = sign_out_at(sydney(2027, 1, 1, 0) + 30 * 60);
    assert!(!after_midnight.contains(&"easter-countdown-crew".to_string()));
    assert!(after_midnight.contains(&"public-holiday-new-years-day".to_string()));
}

fn sign_out_to(state: &mut BadgeState, location_id: &str, category_id: &str) -> Vec<String> {
    apply_event(
        state,
        location_id,
        BadgeEvent::SignOut,
        50_000,
        false,
        Some(category_id),
        None,
    )
    .into_iter()
    .map(|badge| badge.id)
    .collect()
}

const TRAINING_PIARO: &str = "OB9oatj3InVH";
const TRAINER_PIARO: &str = "qgs9Xs1hSTDL";
const ASSESSOR_PIARO: &str = "UOEIfufGm0CW";

#[test]
fn full_circle_needs_training_in_the_same_discipline_at_any_unit() {
    let mut state = BadgeState::default();
    // Teaching first, with no training on record: nothing.
    assert!(
        !sign_out_to(&mut state, "loc-a", TRAINER_PIARO).contains(&"trainer-full-circle".into())
    );
    // Trained in something else.
    sign_out_to(&mut state, "loc-a", "mbkLfxuoDyzT");
    assert!(
        !sign_out_to(&mut state, "loc-a", TRAINER_PIARO).contains(&"trainer-full-circle".into())
    );
    // Trained in PIARO at one unit, then teaches it at another.
    sign_out_to(&mut state, "loc-a", TRAINING_PIARO);
    assert!(
        sign_out_to(&mut state, "loc-b", ASSESSOR_PIARO).contains(&"trainer-full-circle".into())
    );
    // Once per person.
    assert!(
        !sign_out_to(&mut state, "loc-a", TRAINER_PIARO).contains(&"trainer-full-circle".into())
    );
}

#[test]
fn full_circle_folds_storm_and_water_ground_and_heights_together() {
    let mut state = BadgeState::default();
    sign_out_to(&mut state, "loc-a", "wXd1O7sNLChh"); // Training - Storm & Water (old)
    // Trainer - Storm & Water: Heights
    assert!(
        sign_out_to(&mut state, "loc-a", "oqYjg2M9LKEl").contains(&"trainer-full-circle".into())
    );
}

#[test]
fn multi_tool_counts_disciplines_not_categories() {
    let mut state = BadgeState::default();
    // Trainer and Assessor in PIARO are one discipline.
    sign_out_to(&mut state, "loc-a", TRAINER_PIARO);
    sign_out_to(&mut state, "loc-a", ASSESSOR_PIARO);
    // Workshop - Trainer - First Aid, Trainer - Chain Saw, Assessor - RCR.
    for category_id in ["dEfSFXJ3JZ8x", "2K3cfNuoTBYB", "8kJBD0LHgqFr"] {
        assert!(
            !sign_out_to(&mut state, "loc-b", category_id).contains(&"trainer-multi-tool".into())
        );
    }
    // Trainer - VR is the fifth.
    assert!(
        sign_out_to(&mut state, "loc-a", "MiJ9l7SqCDr4").contains(&"trainer-multi-tool".into())
    );
}

#[test]
fn all_rounder_needs_all_four_kinds_of_work() {
    let mut state = BadgeState::default();
    for category_id in [
        TRAINING_PIARO,
        "Xu7e3YQO2L91", // Combat Roles - Storm
        "m61kz8bUD3Rp", // Community Ed. & Media - Public Relations
    ] {
        assert!(
            !sign_out_to(&mut state, "loc-a", category_id).contains(&"easter-all-rounder".into())
        );
    }
    // Other - Maintenance - Equipment, at another unit.
    assert!(
        sign_out_to(&mut state, "loc-b", "ly9uPGjoundF").contains(&"easter-all-rounder".into())
    );
}

#[test]
fn hat_trick_and_unit_hopper_count_distinct_units() {
    let mut state = BadgeState::default();
    let mut earned = Vec::new();
    for (i, location_id) in [
        "loc-1", "loc-1", "loc-2", "loc-3", "loc-4", "loc-5", "loc-6",
    ]
    .into_iter()
    .enumerate()
    {
        let ids: Vec<String> = apply_event(
            &mut state,
            location_id,
            BadgeEvent::CheckIn,
            i as u64,
            false,
            None,
            None,
        )
        .into_iter()
        .map(|badge| badge.id)
        .collect();
        earned.push(ids);
    }
    assert!(earned[2].iter().all(|id| id != "away-hat-trick"));
    assert!(earned[3].contains(&"away-hat-trick".to_string()));
    assert!(earned[5].contains(&"away-unit-hopper".to_string()));
    assert!(
        earned[6]
            .iter()
            .all(|id| id != "away-unit-hopper" && id != "away-hat-trick")
    );
}

#[test]
fn a_passport_check_in_earns_only_the_passport_stamps() {
    let mut state = BadgeState::default();
    let ids = |awarded: Vec<BadgeAward>| -> Vec<String> {
        awarded.into_iter().map(|badge| badge.id).collect()
    };
    // Two units of their own, with badges on.
    for location_id in ["home-1", "home-2"] {
        apply_event(
            &mut state,
            location_id,
            BadgeEvent::CheckIn,
            0,
            false,
            None,
            None,
        );
    }
    let first = ids(apply_passport_check_in(&mut state, "away-1", 10));
    assert_eq!(
        first,
        vec![
            first_signin_location_badge_id("away-1"),
            "away-hat-trick".to_string()
        ]
    );
    // A second sign-in there earns nothing new.
    assert!(apply_passport_check_in(&mut state, "away-1", 20).is_empty());

    let away = &state.locations["away-1"];
    assert_eq!(away.check_in_count, 2);
    assert_eq!(away.away_check_in_count, 0);
    assert_eq!(away.weekend_check_in_count, 0);
    assert_eq!(away.last_check_in_at, None);
}

#[test]
fn iron_shift_needs_twelve_to_twenty_four_hours() {
    let hour = 60 * 60;
    for (hours, expected) in [(11, false), (12, true), (24, true), (25, false)] {
        let mut state = BadgeState::default();
        let awarded = apply_event(
            &mut state,
            "loc-shift",
            BadgeEvent::SignOut,
            1_000_000 + hours * hour,
            false,
            Some("Xu7e3YQO2L91"),
            Some((1_000_000, 1_000_000 + hours * hour)),
        );
        assert_eq!(
            awarded.iter().any(|badge| badge.id == "easter-iron-shift"),
            expected,
            "{hours} hours"
        );
    }
}

#[test]
fn person_wide_badges_ignore_virtual_sign_outs() {
    let mut state = BadgeState::default();
    sign_out_to(&mut state, "loc-a", TRAINING_PIARO);
    let awarded = apply_event(
        &mut state,
        "loc-a",
        BadgeEvent::VirtualSignOut,
        1,
        false,
        Some(TRAINER_PIARO),
        None,
    );
    assert!(
        awarded
            .iter()
            .all(|badge| badge.id != "trainer-full-circle")
    );
}

#[test]
fn distance_km_matches_a_known_distance() {
    // Sydney GPO to Wollongong, about 68 km as the crow flies.
    let km = distance_km((-33.8679, 151.2073), (-34.4248, 150.8931));
    assert!((67.0..70.0).contains(&km), "{km}");
}

#[test]
fn away_distance_badges_award_once_at_their_thresholds() {
    let mut state = BadgeState::default();
    let ids = |awards: Vec<BadgeAward>| -> Vec<String> {
        awards.into_iter().map(|badge| badge.id).collect()
    };
    assert!(ids(apply_away_distance(&mut state, "loc-near", 99.0, 1)).is_empty());
    assert_eq!(
        ids(apply_away_distance(&mut state, "loc-far", 120.0, 2)),
        ["away-over-the-range"]
    );
    assert_eq!(
        ids(apply_away_distance(&mut state, "loc-further", 300.0, 3)),
        ["away-long-haul"]
    );
    assert!(ids(apply_away_distance(&mut state, "loc-away", 400.0, 4)).is_empty());
}

#[test]
fn hours_count_each_sign_in_up_to_twelve_hours() {
    let mut state = BadgeState::default();
    let hour = 60 * 60;
    let mut earned = Vec::new();
    // Four 20-hour sign-ins count as 48 hours, not 80.
    for i in 0..4 {
        let start = 1_000_000 + i * 100 * hour;
        earned.extend(apply_event(
            &mut state,
            "loc-hours",
            BadgeEvent::SignOut,
            start + 20 * hour,
            false,
            Some("Xu7e3YQO2L91"),
            Some((start, start + 20 * hour)),
        ));
    }
    assert_eq!(state.locations["loc-hours"].on_site_seconds, 48 * hour);
    assert!(earned.iter().all(|badge| badge.id != "hours-clocked-on"));
    let fifth = apply_event(
        &mut state,
        "loc-hours",
        BadgeEvent::SignOut,
        2_000_000 + 2 * hour,
        false,
        Some("Xu7e3YQO2L91"),
        Some((2_000_000, 2_000_000 + 2 * hour)),
    );
    assert!(fifth.iter().any(|badge| badge.id == "hours-clocked-on"));
    let progress = progress_for_location(&state, "loc-hours");
    let ton = progress
        .iter()
        .find(|p| p.badge.id == "hours-ton-of-time")
        .unwrap();
    assert_eq!((ton.current, ton.target), (Some(50), Some(100)));
}

#[test]
fn weekend_sign_ins_are_counted_in_sydney_time() {
    let mut state = BadgeState::default();
    // Saturday 31 October 2026, and the Friday before it.
    for timestamp in [sydney(2026, 10, 31, 9), sydney(2026, 10, 30, 19)] {
        apply_event(
            &mut state,
            "loc-wk",
            BadgeEvent::CheckIn,
            timestamp,
            false,
            None,
            None,
        );
    }
    // 11pm UTC on Friday is already Saturday morning in Sydney.
    let late_friday_utc = chrono::Utc
        .with_ymd_and_hms(2026, 11, 6, 23, 0, 0)
        .unwrap()
        .timestamp() as u64;
    apply_event(
        &mut state,
        "loc-wk",
        BadgeEvent::CheckIn,
        late_friday_utc,
        false,
        None,
        None,
    );
    assert_eq!(state.locations["loc-wk"].weekend_check_in_count, 2);
}

#[test]
fn back_on_the_roof_needs_a_second_block_of_five_after_a_gap() {
    let mut state = BadgeState::default();
    let week = 7 * 24 * 60 * 60;
    let mut night = sydney(2026, 2, 3, 19);
    let session = |state: &mut BadgeState, night: u64| -> bool {
        apply_event(
            state,
            "loc-sw",
            BadgeEvent::SignOut,
            night,
            false,
            Some("a4nhHUkrXFEH"),
            None,
        )
        .iter()
        .any(|badge| badge.id == "training-storm-water-back-on-the-roof")
    };
    // First intake: five weekly nights, one with a second sign-out the same day.
    for _ in 0..5 {
        assert!(!session(&mut state, night));
        night += week;
    }
    assert!(!session(&mut state, night - week + 60));
    // Seven weeks off is the same intake, not a new one.
    night += 6 * week;
    assert!(!session(&mut state, night));
    assert_eq!(state.locations["loc-sw"].storm_water_course.blocks, 1);
    // Ten weeks off, then a new intake: the badge on its fifth night.
    night += 10 * week;
    for i in 0..5 {
        assert_eq!(session(&mut state, night), i == 4, "night {i}");
        night += week;
    }
}

#[test]
fn state_stored_before_the_hours_and_course_counters_still_reads() {
    let stored = r#"{"locations":{"loc-1":{"check_in_count":3,"away_check_in_count":0,"sign_out_count":2,"category_sign_out_counts":{},"awarded_badge_ids":["first-steps"],"awarded_badge_times":{"first-steps":1}}}}"#;
    let state = read_state("person-1", Some(stored)).unwrap();
    let location_state = &state.locations["loc-1"];
    assert_eq!(location_state.on_site_seconds, 0);
    assert_eq!(location_state.storm_water_course.blocks, 0);
}

#[test]
fn badge_ids_are_unique() {
    let mut seen = std::collections::HashSet::new();
    for definition in BADGE_DEFINITIONS {
        assert!(
            seen.insert(definition.id),
            "duplicate badge id {:?}",
            definition.id
        );
    }
}

/// The kiosk and admin pages draw every badge from its own file in
/// web/public/image/badges/by-id/, so a badge without one shows a broken image.
#[test]
fn every_badge_has_an_icon_file() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public/image/badges/by-id");
    for definition in BADGE_DEFINITIONS {
        let path = dir.join(format!("{}.svg", definition.id));
        assert!(path.is_file(), "no icon at {}", path.display());
    }
}

/// Emails draw badges from PNG renders (web/public/image/badges/png/), since
/// Gmail and Outlook don't show SVG. `make badge-pngs` makes them.
#[test]
fn every_badge_has_an_email_png() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public/image/badges/png");
    let ids = BADGE_DEFINITIONS
        .iter()
        .map(|definition| definition.id)
        .chain(["first-signin-location-template"]);
    for id in ids {
        let path = dir.join(format!("{id}.png"));
        assert!(
            path.is_file(),
            "no PNG at {} (run make badge-pngs)",
            path.display()
        );
    }
}

#[test]
fn badge_names_are_unique() {
    let mut seen = std::collections::HashSet::new();
    for definition in BADGE_DEFINITIONS {
        assert!(
            seen.insert(definition.name),
            "two badges are called {:?}",
            definition.name
        );
    }
}

#[test]
fn virtual_sign_out_counts_only_towards_its_own_category() {
    let mut state = BadgeState::default();
    let location_id = "loc-virtual";
    // A counter badge this member has reached but not yet been given: only a
    // non-virtual event may award it.
    state
        .locations
        .entry(location_id.to_string())
        .or_default()
        .check_in_count = 5;

    // Under five minutes, so a real sign-out would also earn an easter egg.
    let awarded = apply_event(
        &mut state,
        location_id,
        BadgeEvent::VirtualSignOut,
        700,
        false,
        Some("oOUqPfAMfMdv"),
        Some((650, 700)),
    );
    let ids: Vec<&str> = awarded.iter().map(|badge| badge.id.as_str()).collect();
    assert_eq!(ids, ["myavailability-usage-now-you-see-me"]);

    let location_state = &state.locations[location_id];
    assert_eq!(location_state.sign_out_count, 0);
    assert_eq!(location_state.check_in_count, 5);
    assert_eq!(location_state.category_sign_out_counts["oOUqPfAMfMdv"], 1);
}

#[test]
fn category_any_badge_counts_across_mapped_ids() {
    let mut state = BadgeState::default();
    let location_id = "loc-6";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        700,
        false,
        Some("OB9oatj3InVH"),
        None,
    );
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "training-piaro-situation-aware")
    );

    for ts in 701..709 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::SignOut,
            ts,
            false,
            Some("OB9oatj3InVH"),
            None,
        );
    }

    let tenth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        709,
        false,
        Some("OB9oatj3InVH"),
        None,
    );
    assert!(
        !tenth
            .iter()
            .any(|badge| badge.id == "training-piaro-map-whisperer")
    );
}

#[test]
fn workshop_badges_count_across_attendance_and_participant_categories() {
    let mut state = BadgeState::default();
    let location_id = "loc-workshop";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        800,
        false,
        Some("tbOiiUjRMoPt"),
        None,
    );
    assert!(first.iter().any(|badge| badge.id == "workshop-kickoff"));

    for ts in 801..809 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::SignOut,
            ts,
            false,
            Some("BsNMfg0H1ehM"),
            None,
        );
    }

    let tenth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        810,
        false,
        Some("BsNMfg0H1ehM"),
        None,
    );
    assert!(tenth.iter().any(|badge| badge.id == "workshop-regular"));
}

#[test]
fn accredited_rescue_role_badges_count_across_subcategories() {
    let mut state = BadgeState::default();
    let location_id = "loc-rescue-role";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        820,
        false,
        Some("bi3X5omY9NS5"),
        None,
    );
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "accredited-rescue-role-first-on-scene")
    );

    for ts in 821..829 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::SignOut,
            ts,
            false,
            Some("kRVkibutOxMf"),
            None,
        );
    }

    let tenth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        830,
        false,
        Some("cf9AnZsuMLxg"),
        None,
    );
    assert!(
        tenth
            .iter()
            .any(|badge| badge.id == "accredited-rescue-role-rescue-regular")
    );

    for ts in 831..845 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::SignOut,
            ts,
            false,
            Some("Oc8kSgyTtWaW"),
            None,
        );
    }

    let twenty_fifth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        846,
        false,
        Some("o3tOhfsOgFmY"),
        None,
    );
    assert!(
        twenty_fifth
            .iter()
            .any(|badge| badge.id == "accredited-rescue-role-rescue-specialist")
    );

    for ts in 847..896 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::SignOut,
            ts,
            false,
            Some("3Qnl53IQTywx"),
            None,
        );
    }

    let seventy_fifth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        897,
        false,
        Some("bi3X5omY9NS5"),
        None,
    );
    assert!(
        seventy_fifth
            .iter()
            .any(|badge| badge.id == "accredited-rescue-role-rescue-royalty")
    );
}

#[test]
fn storm_trooper_awards_after_four_consecutive_days() {
    let mut state = BadgeState::default();
    let location_id = "loc-storm-streak";

    for day in 0..3 {
        let now_sec = chrono_tz::Australia::Sydney
            .with_ymd_and_hms(2026, 7, 1 + day, 9, 0, 0)
            .single()
            .unwrap()
            .timestamp() as u64;

        let awards = apply_event(
            &mut state,
            location_id,
            BadgeEvent::SignOut,
            now_sec,
            false,
            Some("Xu7e3YQO2L91"),
            None,
        );
        assert!(
            !awards
                .iter()
                .any(|badge| badge.id == "combat-roles-storm-storm-trooper-streak")
        );
    }

    let fourth_day = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2026, 7, 4, 9, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;
    let awards = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        fourth_day,
        false,
        Some("Xu7e3YQO2L91"),
        None,
    );

    assert!(
        awards
            .iter()
            .any(|badge| badge.id == "combat-roles-storm-storm-trooper-streak")
    );
}

#[test]
fn sign_out_easter_badges_award_from_time_conditions() {
    let mut state = BadgeState::default();
    let location_id = "loc-7";

    let quick = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        900,
        false,
        Some("JxJaXiWKdJOs"),
        Some((1000, 1000 + 60)),
    );
    assert!(
        quick
            .iter()
            .any(|badge| badge.id == "easter-just-five-minutes")
    );

    let midnight = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        901,
        false,
        Some("JxJaXiWKdJOs"),
        Some((
            chrono_tz::Australia::Sydney
                .with_ymd_and_hms(2026, 7, 1, 23, 59, 0)
                .single()
                .unwrap()
                .timestamp() as u64,
            chrono_tz::Australia::Sydney
                .with_ymd_and_hms(2026, 7, 2, 0, 1, 0)
                .single()
                .unwrap()
                .timestamp() as u64,
        )),
    );
    assert!(
        midnight
            .iter()
            .any(|badge| badge.id == "easter-midnight-oil")
    );
}

#[test]
fn check_in_easter_badge_awards_after_six_month_gap() {
    let mut state = BadgeState::default();
    let location_id = "loc-gap";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1_000,
        false,
        None,
        None,
    );
    assert!(
        !first
            .iter()
            .any(|badge| badge.id == "easter-forgot-my-password")
    );

    let almost_six_months = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1_000 + SIX_MONTHS_SECONDS - 1,
        false,
        None,
        None,
    );
    assert!(
        !almost_six_months
            .iter()
            .any(|badge| badge.id == "easter-forgot-my-password")
    );

    let six_months_later = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1_000 + (2 * SIX_MONTHS_SECONDS),
        false,
        None,
        None,
    );
    assert!(
        six_months_later
            .iter()
            .any(|badge| badge.id == "easter-forgot-my-password")
    );

    let extra = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1_000 + (2 * SIX_MONTHS_SECONDS) + 10,
        false,
        None,
        None,
    );
    assert!(
        !extra
            .iter()
            .any(|badge| badge.id == "easter-forgot-my-password")
    );
}

#[test]
fn undisplayed_awards_can_be_marked_displayed() {
    let mut state = BadgeState::default();
    let location_id = "loc-display";

    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1000,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1001,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1002,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1003,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        1004,
        false,
        None,
        None,
    );

    let undisplayed = undisplayed_awards_for_location(&state, location_id);
    assert_eq!(undisplayed.len(), 3);
    assert!(
        undisplayed
            .iter()
            .any(|award| award.badge.id == "first-signin-location-loc-display")
    );
    assert!(
        undisplayed
            .iter()
            .any(|award| award.badge.id == "first-steps")
    );
    assert!(
        undisplayed
            .iter()
            .any(|award| award.badge.id == "checkin-momentum-builder")
    );

    mark_awards_displayed(
        &mut state,
        location_id,
        &undisplayed
            .iter()
            .map(|award| award.badge.id.clone())
            .collect::<Vec<String>>(),
    );

    assert!(undisplayed_awards_for_location(&state, location_id).is_empty());
}

#[test]
fn undisplayed_awards_all_locations_surfaces_badges_from_other_locations() {
    let mut state = BadgeState::default();

    let _ = apply_event(
        &mut state,
        "loc-disabled",
        BadgeEvent::CheckIn,
        1000,
        false,
        None,
        None,
    );
    let _ = apply_event(
        &mut state,
        "loc-enabled",
        BadgeEvent::CheckIn,
        2000,
        false,
        None,
        None,
    );

    let undisplayed = undisplayed_awards_all_locations(&state);
    assert!(
        undisplayed
            .iter()
            .any(|award| award.badge.id == "first-signin-location-loc-disabled")
    );
    assert!(
        undisplayed
            .iter()
            .any(|award| award.badge.id == "first-signin-location-loc-enabled")
    );

    mark_awards_displayed_all_locations(
        &mut state,
        &["first-signin-location-loc-enabled".to_string()],
    );

    let remaining = undisplayed_awards_all_locations(&state);
    assert!(
        remaining
            .iter()
            .any(|award| award.badge.id == "first-signin-location-loc-disabled")
    );
    assert!(
        !remaining
            .iter()
            .any(|award| award.badge.id == "first-signin-location-loc-enabled")
    );
}

#[test]
fn undisplayed_awards_all_locations_dedupes_badge_earned_at_two_locations() {
    // A generic (non location-specific) badge can be independently triggered by
    // each location's own progress counters. Since badges are global to the
    // person, that must collapse to a single undisplayed award, and marking it
    // displayed must suppress it everywhere — not just in the location it was
    // most recently earned at.
    let mut state = BadgeState::default();

    for ts in 1000..1005 {
        let _ = apply_event(
            &mut state,
            "loc-a",
            BadgeEvent::CheckIn,
            ts,
            false,
            None,
            None,
        );
    }
    for ts in 2000..2005 {
        let _ = apply_event(
            &mut state,
            "loc-b",
            BadgeEvent::CheckIn,
            ts,
            false,
            None,
            None,
        );
    }

    let momentum_awards = undisplayed_awards_all_locations(&state)
        .into_iter()
        .filter(|award| award.badge.id == "checkin-momentum-builder")
        .count();
    assert_eq!(
        momentum_awards, 1,
        "same badge earned independently at two locations must dedupe to one award"
    );

    mark_awards_displayed_all_locations(&mut state, &["checkin-momentum-builder".to_string()]);

    assert!(
        !undisplayed_awards_all_locations(&state)
            .iter()
            .any(|award| award.badge.id == "checkin-momentum-builder"),
        "marking displayed must suppress the badge regardless of which location's \
         bucket it lives in"
    );
}

#[test]
fn away_sign_in_badges_award_with_funny_names() {
    let mut state = BadgeState::default();
    let location_id = "away-loc";

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        2000,
        true,
        None,
        None,
    );
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "away-checkin-suitcase-stowaway")
    );
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "first-signin-location-away-loc")
    );

    for ts in 2001..2004 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::CheckIn,
            ts,
            true,
            None,
            None,
        );
    }

    let fifth = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        2004,
        true,
        None,
        None,
    );
    assert!(
        fifth
            .iter()
            .any(|badge| badge.id == "away-checkin-map-goblin")
    );
    assert!(
        fifth
            .iter()
            .any(|badge| badge.id == "away-checkin-map-goblin" && badge.icon == "map")
    );

    let extra = apply_event(
        &mut state,
        location_id,
        BadgeEvent::CheckIn,
        2005,
        true,
        None,
        None,
    );
    assert!(
        !extra
            .iter()
            .any(|badge| badge.id == "first-signin-location-away-loc")
    );

    let second_location = apply_event(
        &mut state,
        "away-loc-2",
        BadgeEvent::CheckIn,
        3000,
        true,
        None,
        None,
    );
    assert!(
        second_location
            .iter()
            .any(|badge| badge.id == "first-signin-location-away-loc-2")
    );

    let undisplayed_first_location = undisplayed_awards_for_location(&state, location_id);
    assert!(
        undisplayed_first_location
            .iter()
            .any(|award| award.badge.id == "first-signin-location-away-loc")
    );
}

#[test]
fn fixed_date_public_holiday_badges_award_once_per_holiday() {
    let mut state = BadgeState::default();
    let location_id = "loc-public-holiday";

    let april_fools_2026 = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2026, 4, 1, 10, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;
    let april_fools_award = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        april_fools_2026,
        false,
        Some("KfSya4BaVcN5"),
        None,
    );
    assert!(
        april_fools_award
            .iter()
            .any(|badge| badge.id == "public-holiday-april-fools-day")
    );

    let april_fools_2027 = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2027, 4, 1, 10, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;
    let second_april_fools = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        april_fools_2027,
        false,
        Some("KfSya4BaVcN5"),
        None,
    );
    assert!(
        !second_april_fools
            .iter()
            .any(|badge| badge.id == "public-holiday-april-fools-day")
    );

    let xmas_2026 = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2026, 12, 25, 10, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;

    let first = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        xmas_2026,
        false,
        Some("KfSya4BaVcN5"),
        None,
    );
    assert!(
        first
            .iter()
            .any(|badge| badge.id == "public-holiday-christmas-day")
    );

    let xmas_2027 = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2027, 12, 25, 10, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;
    let second_xmas = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        xmas_2027,
        false,
        Some("KfSya4BaVcN5"),
        None,
    );
    assert!(
        !second_xmas
            .iter()
            .any(|badge| badge.id == "public-holiday-christmas-day")
    );

    let boxing_day_2026 = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2026, 12, 26, 10, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;
    let boxing_award = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        boxing_day_2026,
        false,
        Some("KfSya4BaVcN5"),
        None,
    );
    assert!(
        boxing_award
            .iter()
            .any(|badge| badge.id == "public-holiday-boxing-day")
    );
}

#[test]
fn fixed_date_public_holiday_badges_do_not_award_on_non_holiday_dates() {
    let mut state = BadgeState::default();
    let location_id = "loc-non-holiday";

    let non_holiday = chrono_tz::Australia::Sydney
        .with_ymd_and_hms(2026, 3, 3, 10, 0, 0)
        .single()
        .unwrap()
        .timestamp() as u64;

    let awards = apply_event(
        &mut state,
        location_id,
        BadgeEvent::SignOut,
        non_holiday,
        false,
        Some("KfSya4BaVcN5"),
        None,
    );

    assert!(
        !awards
            .iter()
            .any(|badge| badge.id == "public-holiday-christmas-day")
    );
    assert!(
        !awards
            .iter()
            .any(|badge| badge.id == "public-holiday-april-fools-day")
    );
}

#[test]
fn counter_badge_progress_reports_current_and_target() {
    let mut state = BadgeState::default();
    let location_id = "loc-progress";

    for i in 0..3 {
        let _ = apply_event(
            &mut state,
            location_id,
            BadgeEvent::CheckIn,
            1000 + i,
            false,
            None,
            None,
        );
    }

    let progress = progress_for_location(&state, location_id);
    let momentum_builder = progress
        .iter()
        .find(|p| p.badge.id == "checkin-momentum-builder")
        .unwrap();
    assert_eq!(momentum_builder.current, Some(3));
    assert_eq!(momentum_builder.target, Some(5));
    assert!(!momentum_builder.earned);

    let all_locations_progress = progress_all_locations(&state);
    let momentum_builder_all = all_locations_progress
        .iter()
        .find(|p| p.badge.id == "checkin-momentum-builder")
        .unwrap();
    assert_eq!(momentum_builder_all.current, Some(3));
    assert_eq!(momentum_builder_all.target, Some(5));
}

#[test]
fn manual_and_fixed_date_badges_have_no_progress() {
    let state = BadgeState::default();
    let progress = progress_all_locations(&state);

    let four_week_rhythm = progress
        .iter()
        .find(|p| p.badge.id == "four-week-rhythm")
        .unwrap();
    assert_eq!(four_week_rhythm.current, None);
    assert_eq!(four_week_rhythm.target, None);

    let xmas = progress
        .iter()
        .find(|p| p.badge.id == "public-holiday-christmas-day")
        .unwrap();
    assert_eq!(xmas.current, None);
    assert_eq!(xmas.target, None);
}

#[test]
fn weekly_sign_in_streak_badges_climb_one_tier_per_rung() {
    // 4, 12, 26 and 52 weeks, in the order badge_nightly checks them.
    let tiers: Vec<&str> = [
        "four-week-rhythm",
        "easter-habit-formed",
        "habit-half-year",
        "habit-year-round",
    ]
    .into_iter()
    .map(|id| badge_definition_by_id(id).unwrap().tier)
    .collect();
    assert_eq!(tiers, ["starter", "bronze", "silver", "gold"]);
}
