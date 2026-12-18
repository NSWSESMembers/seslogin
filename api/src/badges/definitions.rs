//! Every badge, and the rule that earns it.

use super::categories::{
    ACCREDITED_RESCUE_ROLE_CATEGORY_IDS, ATTEND_EXERCISE_SES_CATEGORY_IDS,
    COMMUNITY_ED_MEDIA_CATEGORY_IDS, MAINTENANCE_EQUIPMENT_CATEGORY_IDS,
    SUPPORT_ROLES_CATEGORY_IDS, TRAINER_OPERATE_COMMS_CATEGORY_IDS,
    TRAINER_OR_ASSESSOR_CATEGORY_IDS, TRAINER_PIARO_CATEGORY_IDS, TRAINER_STORM_WATER_CATEGORY_IDS,
    TRAINING_AIIMS_CATEGORY_IDS, TRAINING_CHAIN_SAW_CATEGORY_IDS, TRAINING_DRIVE_CATEGORY_IDS,
    TRAINING_FIELD_CORE_SKILLS_CATEGORY_IDS, TRAINING_FIRST_AID_CATEGORY_IDS,
    TRAINING_FLOOD_RESCUE_CATEGORY_IDS, TRAINING_LAND_SEARCH_CATEGORY_IDS,
    TRAINING_MAP_NAV_CATEGORY_IDS, TRAINING_OPERATE_COMMS_CATEGORY_IDS,
    TRAINING_OTHER_CATEGORY_IDS, TRAINING_PIARO_CATEGORY_IDS, TRAINING_RCR_CATEGORY_IDS,
    TRAINING_STORM_WATER_CATEGORY_IDS, TRAINING_TRAFFIC_SAFETY_CATEGORY_IDS,
    TRAINING_VR_CATEGORY_IDS, UNIT_MEETING_MUSTER_CATEGORY_IDS,
    WORKSHOP_ATTENDANCE_OR_PARTICIPANT_CATEGORY_IDS,
};
use super::state::LocationBadgeProgress;

#[derive(Clone, Copy)]
pub(super) enum BadgeMetric {
    CheckIn,
    SignOut,
    OnSiteHours,
    WeekendCheckIn,
}

impl BadgeMetric {
    pub(super) fn value(self, location_state: &LocationBadgeProgress) -> u64 {
        match self {
            BadgeMetric::CheckIn => location_state.check_in_count,
            BadgeMetric::SignOut => location_state.sign_out_count,
            BadgeMetric::OnSiteHours => location_state.on_site_seconds / 3600,
            BadgeMetric::WeekendCheckIn => location_state.weekend_check_in_count,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum BadgeRule {
    Counter {
        metric: BadgeMetric,
        threshold: u64,
    },
    CategorySignOut {
        category_id: &'static str,
        threshold: u64,
    },
    CategorySignOutConsecutiveDays {
        category_id: &'static str,
        days: u64,
    },
    CategorySignOutAny {
        category_ids: &'static [&'static str],
        threshold: u64,
        source: &'static str,
    },
    AwayCheckIn {
        threshold: u64,
    },
    FixedDatePublicHolidaySignOut {
        month: u32,
        day: u32,
    },
    FridayThe13thSignOut,
    /// Came back for this many Storm and Water training blocks.
    StormWaterCourseBlocks {
        count: u64,
    },
    /// A teaching sign-out in a discipline the member has a training sign-out in.
    TrainThenTeach,
    /// Taught or assessed in this many `TEACHING_DISCIPLINES`.
    TeachingDisciplines {
        count: usize,
    },
    /// Signed out to training, an operational role, community ed and admin or
    /// maintenance.
    AllRounder,
    /// Signed in at this many locations.
    DistinctLocations {
        count: usize,
    },
    /// Signed in at a location at least this far from the member's nearest unit; see `apply_away_distance`.
    AwayDistance {
        km: u32,
    },
    Manual,
}

#[derive(Clone, Copy)]
pub(super) struct BadgeDefinition {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) tier: &'static str,
    pub(super) rule: BadgeRule,
}

pub(super) const FIRST_SIGNIN_LOCATION_BADGE_PREFIX: &str = "first-signin-location-";
pub(super) const FIRST_AWAY_SIGNIN_LOCATION_BADGE_PREFIX: &str = "first-away-signin-location-";

pub(super) const BADGE_DEFINITIONS: &[BadgeDefinition] = &[
    BadgeDefinition {
        id: "first-steps",
        name: "First Steps",
        description: "First sign-in complete.",
        tier: "starter",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "checkin-momentum-builder",
        name: "Momentum Builder",
        description: "5 sign-ins completed.",
        tier: "bronze",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 5,
        },
    },
    BadgeDefinition {
        id: "steady-strider",
        name: "Steady Strider",
        description: "25 sign-ins completed.",
        tier: "silver",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 25,
        },
    },
    BadgeDefinition {
        id: "legacy-legend",
        name: "Legacy Legend",
        description: "500 sign-ins completed.",
        tier: "gold",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 500,
        },
    },
    BadgeDefinition {
        id: "checkin-century-mark",
        name: "Century Mark",
        description: "100 sign-ins completed.",
        tier: "silver",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 100,
        },
    },
    BadgeDefinition {
        id: "checkin-quarter-thousand",
        name: "Quarter Thousand",
        description: "250 sign-ins completed.",
        tier: "silver",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 250,
        },
    },
    BadgeDefinition {
        id: "checkin-thousand-club",
        name: "Thousand Club",
        description: "1,000 sign-ins completed.",
        tier: "gold",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::CheckIn,
            threshold: 1000,
        },
    },
    BadgeDefinition {
        id: "away-checkin-suitcase-stowaway",
        name: "Suitcase Stowaway",
        description: "First away sign-in completed.",
        tier: "starter",
        rule: BadgeRule::AwayCheckIn { threshold: 1 },
    },
    BadgeDefinition {
        id: "away-checkin-map-goblin",
        name: "Map Goblin",
        description: "5 away sign-ins completed.",
        tier: "bronze",
        rule: BadgeRule::AwayCheckIn { threshold: 5 },
    },
    BadgeDefinition {
        id: "away-checkin-road-comedian",
        name: "Road Comedian",
        description: "15 away sign-ins completed.",
        tier: "silver",
        rule: BadgeRule::AwayCheckIn { threshold: 15 },
    },
    BadgeDefinition {
        id: "away-checkin-interstate-icon",
        name: "Interstate Icon",
        description: "40 away sign-ins completed.",
        tier: "gold",
        rule: BadgeRule::AwayCheckIn { threshold: 40 },
    },
    BadgeDefinition {
        id: "clean-finish",
        name: "Clean Finish",
        description: "First sign-out complete.",
        tier: "starter",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::SignOut,
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "public-holiday-new-years-day",
        name: "New Year Starter",
        description: "Sign out on New Year's Day.",
        tier: "starter",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 1, day: 1 },
    },
    BadgeDefinition {
        id: "public-holiday-australia-day",
        name: "Aussie Day Duty",
        description: "Sign out on Australia Day.",
        tier: "bronze",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 1, day: 26 },
    },
    BadgeDefinition {
        id: "public-holiday-anzac-day",
        name: "ANZAC Acknowledger",
        description: "Sign out on ANZAC Day.",
        tier: "silver",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 4, day: 25 },
    },
    BadgeDefinition {
        id: "public-holiday-april-fools-day",
        name: "Pinch and a Punch",
        description: "Sign out on April Fools' Day.",
        tier: "starter",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 4, day: 1 },
    },
    BadgeDefinition {
        id: "public-holiday-christmas-day",
        name: "Xmas Day Watch",
        description: "Sign out on Christmas Day.",
        tier: "gold",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 12, day: 25 },
    },
    BadgeDefinition {
        id: "public-holiday-boxing-day",
        name: "Boxing Day Crew",
        description: "Sign out on Boxing Day.",
        tier: "gold",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 12, day: 26 },
    },
    BadgeDefinition {
        id: "accuracy-ace",
        name: "Accuracy Ace",
        description: "50 sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::SignOut,
            threshold: 50,
        },
    },
    BadgeDefinition {
        id: "four-week-rhythm",
        name: "Four-Week Rhythm",
        description: "4-week sign-in streak completed.",
        tier: "starter",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "habit-half-year",
        name: "Half-Year Habit",
        description: "26-week sign-in streak completed.",
        tier: "silver",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "habit-year-round",
        name: "Year-Round Regular",
        description: "52-week sign-in streak completed.",
        tier: "gold",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "habit-twelve-for-twelve",
        name: "Twelve for Twelve",
        description: "Signed in during every month of a calendar year.",
        tier: "bronze",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "deployment-back-to-back",
        name: "Back-to-Back",
        description: "Signed in on 5 days in a row.",
        tier: "silver",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "deployment-full-deployment",
        name: "Full Deployment",
        description: "Signed in on 7 days in a row.",
        tier: "gold",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "service-one-year-in",
        name: "One Year In",
        description: "Signed in a year after your first sign-in.",
        tier: "starter",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "service-five-seasons",
        name: "Five Seasons",
        description: "Still signing in 5 years after your first.",
        tier: "silver",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "service-decade-of-duty",
        name: "Decade of Duty",
        description: "Still signing in 10 years after your first.",
        tier: "gold",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-lights-on",
        name: "Lights On",
        description: "First to arrive on 10 busy days in a year.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-lights-off",
        name: "Lights Off",
        description: "Last to leave on 10 busy days in a year.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-full-house",
        name: "Full House",
        description: "Signed in on a day with 30 or more members at the unit.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "combat-roles-storm-eye-opener",
        name: "Eye of the Storm",
        description: "First Storm sign-out completed.",
        tier: "starter",
        rule: BadgeRule::CategorySignOut {
            category_id: "Xu7e3YQO2L91",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "combat-roles-storm-thunder-ten",
        name: "Thunder Ten",
        description: "10 Storm sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOut {
            category_id: "Xu7e3YQO2L91",
            threshold: 10,
        },
    },
    BadgeDefinition {
        id: "combat-roles-storm-gale-force",
        name: "Gale Force",
        description: "25 Storm sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOut {
            category_id: "Xu7e3YQO2L91",
            threshold: 25,
        },
    },
    BadgeDefinition {
        id: "combat-roles-storm-calm-after",
        name: "Calm After the Storm",
        description: "75 Storm sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOut {
            category_id: "Xu7e3YQO2L91",
            threshold: 75,
        },
    },
    BadgeDefinition {
        id: "combat-roles-storm-storm-trooper-streak",
        name: "Storm Trooper",
        description: "4-day Storm sign-out streak completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutConsecutiveDays {
            category_id: "Xu7e3YQO2L91",
            days: 4,
        },
    },
    BadgeDefinition {
        id: "trainer-storm-water-splash-class",
        name: "Splash Class",
        description: "First Trainer Storm and Water sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINER_STORM_WATER_CATEGORY_IDS,
            threshold: 1,
            source: "Trainer Storm and Water",
        },
    },
    BadgeDefinition {
        id: "training-beacon-light-work",
        name: "Light Work",
        description: "First Beacon training sign-out.",
        tier: "silver",
        rule: BadgeRule::CategorySignOut {
            category_id: "LEnc4hCVnidW",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "training-job-ready-hired-vibe",
        name: "Hired Vibes",
        description: "First Job Ready training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOut {
            category_id: "JxJaXiWKdJOs",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "training-fit-for-role-perfect-fit",
        name: "Perfect Fit",
        description: "First Fit for Role training sign-out.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOut {
            category_id: "V4dyh0T2vjfd",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "other-other-oddball",
        name: "Oddball",
        description: "First Other sign-out completed.",
        tier: "starter",
        rule: BadgeRule::CategorySignOut {
            category_id: "KfSya4BaVcN5",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "other-other-misc-chief",
        name: "Misc Chief",
        description: "10 Other sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOut {
            category_id: "KfSya4BaVcN5",
            threshold: 10,
        },
    },
    BadgeDefinition {
        id: "other-other-etcetera-veteran",
        name: "Etcetera Veteran",
        description: "25 Other sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOut {
            category_id: "KfSya4BaVcN5",
            threshold: 25,
        },
    },
    BadgeDefinition {
        id: "other-other-one-of-a-kind",
        name: "One of a Kind",
        description: "75 Other sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOut {
            category_id: "KfSya4BaVcN5",
            threshold: 75,
        },
    },
    BadgeDefinition {
        id: "maintenance-building-land-fixer-upper",
        name: "Fixer Upper",
        description: "First Building/Land maintenance sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOut {
            category_id: "MBaJJzYArrxi",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "maintenance-building-land-ground-control",
        name: "Ground Control",
        description: "10 Building/Land maintenance sign-outs.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOut {
            category_id: "MBaJJzYArrxi",
            threshold: 10,
        },
    },
    BadgeDefinition {
        id: "maintenance-building-land-brick-by-brick",
        name: "Brick by Brick",
        description: "25 Building/Land maintenance sign-outs.",
        tier: "silver",
        rule: BadgeRule::CategorySignOut {
            category_id: "MBaJJzYArrxi",
            threshold: 25,
        },
    },
    BadgeDefinition {
        id: "maintenance-building-land-landmark-legend",
        name: "Landmark Legend",
        description: "75 Building/Land maintenance sign-outs.",
        tier: "gold",
        rule: BadgeRule::CategorySignOut {
            category_id: "MBaJJzYArrxi",
            threshold: 75,
        },
    },
    BadgeDefinition {
        id: "other-administration-paper-trail",
        name: "Paper Trail",
        description: "First Administration sign-out completed.",
        tier: "starter",
        rule: BadgeRule::CategorySignOut {
            category_id: "iP1cxp6Oygoc",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "other-administration-form-force",
        name: "Form Force",
        description: "10 Administration sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOut {
            category_id: "iP1cxp6Oygoc",
            threshold: 10,
        },
    },
    BadgeDefinition {
        id: "other-administration-clerically-speaking",
        name: "Clerically Speaking",
        description: "25 Administration sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOut {
            category_id: "iP1cxp6Oygoc",
            threshold: 25,
        },
    },
    BadgeDefinition {
        id: "other-administration-admin-istrator",
        name: "Admin-istrator",
        description: "75 Administration sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOut {
            category_id: "iP1cxp6Oygoc",
            threshold: 75,
        },
    },
    BadgeDefinition {
        id: "myavailability-usage-now-you-see-me",
        name: "Now You See Me",
        description: "First myAvailability use.",
        tier: "starter",
        rule: BadgeRule::CategorySignOut {
            category_id: "oOUqPfAMfMdv",
            threshold: 1,
        },
    },
    BadgeDefinition {
        id: "myavailability-usage-digitally-aware",
        name: "Digitally Aware",
        description: "myAvailability used 10 times.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOut {
            category_id: "oOUqPfAMfMdv",
            threshold: 10,
        },
    },
    BadgeDefinition {
        id: "myavailability-usage-slot-machine",
        name: "Slot Machine",
        description: "myAvailability used 50 times.",
        tier: "silver",
        rule: BadgeRule::CategorySignOut {
            category_id: "oOUqPfAMfMdv",
            threshold: 50,
        },
    },
    BadgeDefinition {
        id: "myavailability-usage-availability-ace",
        name: "Availability Ace",
        description: "myAvailability used 200 times.",
        tier: "gold",
        rule: BadgeRule::CategorySignOut {
            category_id: "oOUqPfAMfMdv",
            threshold: 200,
        },
    },
    BadgeDefinition {
        id: "training-piaro-situation-aware",
        name: "First Response",
        description: "First PIARO training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_PIARO_CATEGORY_IDS,
            threshold: 1,
            source: "Training - PIARO",
        },
    },
    BadgeDefinition {
        id: "training-operate-comms-can-you-read-me",
        name: "Can You Read Me?",
        description: "First Operate Comms training sign-out.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_OPERATE_COMMS_CATEGORY_IDS,
            threshold: 1,
            source: "Training - Operate Comms. Equip.",
        },
    },
    BadgeDefinition {
        id: "training-field-core-skills-boots-on",
        name: "Boots On",
        description: "First Field Core Skills training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_FIELD_CORE_SKILLS_CATEGORY_IDS,
            threshold: 1,
            source: "Training - Field Core Skills",
        },
    },
    BadgeDefinition {
        id: "maintenance-equipment-tool-time",
        name: "Tool Time",
        description: "First Maintenance Equipment sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: MAINTENANCE_EQUIPMENT_CATEGORY_IDS,
            threshold: 1,
            source: "Other - Maintenance - Equipment",
        },
    },
    BadgeDefinition {
        id: "maintenance-equipment-grease-monkey",
        name: "Grease Monkey",
        description: "10 Maintenance Equipment sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: MAINTENANCE_EQUIPMENT_CATEGORY_IDS,
            threshold: 10,
            source: "Other - Maintenance - Equipment",
        },
    },
    BadgeDefinition {
        id: "maintenance-equipment-maintenance-maestro",
        name: "Maintenance Maestro",
        description: "25 Maintenance Equipment sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: MAINTENANCE_EQUIPMENT_CATEGORY_IDS,
            threshold: 25,
            source: "Other - Maintenance - Equipment",
        },
    },
    BadgeDefinition {
        id: "maintenance-equipment-keeper-of-the-kit",
        name: "Keeper of the Kit",
        description: "75 Maintenance Equipment sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: MAINTENANCE_EQUIPMENT_CATEGORY_IDS,
            threshold: 75,
            source: "Other - Maintenance - Equipment",
        },
    },
    BadgeDefinition {
        id: "training-other-side-quest",
        name: "Side Quest",
        description: "First Other training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_OTHER_CATEGORY_IDS,
            threshold: 1,
            source: "Training - Other",
        },
    },
    BadgeDefinition {
        id: "unit-meeting-muster-present",
        name: "Present!",
        description: "First Unit Meeting/Muster sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: UNIT_MEETING_MUSTER_CATEGORY_IDS,
            threshold: 1,
            source: "Other - Unit Meeting/Muster",
        },
    },
    BadgeDefinition {
        id: "unit-meeting-muster-regular-face",
        name: "Regular Face",
        description: "10 Unit Meeting/Muster sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: UNIT_MEETING_MUSTER_CATEGORY_IDS,
            threshold: 10,
            source: "Other - Unit Meeting/Muster",
        },
    },
    BadgeDefinition {
        id: "unit-meeting-muster-muster-master",
        name: "Muster Master",
        description: "25 Unit Meeting/Muster sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: UNIT_MEETING_MUSTER_CATEGORY_IDS,
            threshold: 25,
            source: "Other - Unit Meeting/Muster",
        },
    },
    BadgeDefinition {
        id: "unit-meeting-muster-roll-call-royalty",
        name: "Roll Call Royalty",
        description: "100 Unit Meeting/Muster sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: UNIT_MEETING_MUSTER_CATEGORY_IDS,
            threshold: 100,
            source: "Other - Unit Meeting/Muster",
        },
    },
    BadgeDefinition {
        id: "trainer-piaro-passing-it-on",
        name: "Passing It On",
        description: "First Trainer PIARO sign-out.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINER_PIARO_CATEGORY_IDS,
            threshold: 1,
            source: "Trainer - PIARO",
        },
    },
    BadgeDefinition {
        id: "trainer-operate-comms-mic-check",
        name: "Mic Check",
        description: "First Trainer Operate Comms sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINER_OPERATE_COMMS_CATEGORY_IDS,
            threshold: 1,
            source: "Trainer - Operate Comms. Equip.",
        },
    },
    BadgeDefinition {
        id: "training-traffic-safety-cone-ranger",
        name: "Cone Ranger",
        description: "First Traffic Safety training sign-out.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_TRAFFIC_SAFETY_CATEGORY_IDS,
            threshold: 1,
            source: "Training - Traffic Safety",
        },
    },
    BadgeDefinition {
        id: "attend-exercise-ses-practice-makes",
        name: "Practice Makes",
        description: "First SES exercise sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ATTEND_EXERCISE_SES_CATEGORY_IDS,
            threshold: 1,
            source: "Other - Attend Exercise - SES",
        },
    },
    BadgeDefinition {
        id: "attend-exercise-ses-exercise-enthusiast",
        name: "Exercise Enthusiast",
        description: "10 SES exercise sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ATTEND_EXERCISE_SES_CATEGORY_IDS,
            threshold: 10,
            source: "Other - Attend Exercise - SES",
        },
    },
    BadgeDefinition {
        id: "attend-exercise-ses-simulation-specialist",
        name: "Simulation Specialist",
        description: "25 SES exercise sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ATTEND_EXERCISE_SES_CATEGORY_IDS,
            threshold: 25,
            source: "Other - Attend Exercise - SES",
        },
    },
    BadgeDefinition {
        id: "attend-exercise-ses-exercise-extraordinaire",
        name: "Exercise Extraordinaire",
        description: "75 SES exercise sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ATTEND_EXERCISE_SES_CATEGORY_IDS,
            threshold: 75,
            source: "Other - Attend Exercise - SES",
        },
    },
    BadgeDefinition {
        id: "accredited-rescue-role-first-on-scene",
        name: "First on Scene",
        description: "First Accredited Rescue Role sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ACCREDITED_RESCUE_ROLE_CATEGORY_IDS,
            threshold: 1,
            source: "Accredited Rescue Role",
        },
    },
    BadgeDefinition {
        id: "accredited-rescue-role-rescue-regular",
        name: "Rescue Regular",
        description: "10 Accredited Rescue Role sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ACCREDITED_RESCUE_ROLE_CATEGORY_IDS,
            threshold: 10,
            source: "Accredited Rescue Role",
        },
    },
    BadgeDefinition {
        id: "accredited-rescue-role-rescue-specialist",
        name: "Rescue Specialist",
        description: "25 Accredited Rescue Role sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ACCREDITED_RESCUE_ROLE_CATEGORY_IDS,
            threshold: 25,
            source: "Accredited Rescue Role",
        },
    },
    BadgeDefinition {
        id: "accredited-rescue-role-rescue-royalty",
        name: "Rescue Royalty",
        description: "75 Accredited Rescue Role sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: ACCREDITED_RESCUE_ROLE_CATEGORY_IDS,
            threshold: 75,
            source: "Accredited Rescue Role",
        },
    },
    BadgeDefinition {
        id: "workshop-kickoff",
        name: "Name Tag Speedrun",
        description: "First workshop sign-out completed.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: WORKSHOP_ATTENDANCE_OR_PARTICIPANT_CATEGORY_IDS,
            threshold: 1,
            source: "Workshop",
        },
    },
    BadgeDefinition {
        id: "workshop-regular",
        name: "Slide Deck Sidekick",
        description: "10 workshop sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: WORKSHOP_ATTENDANCE_OR_PARTICIPANT_CATEGORY_IDS,
            threshold: 10,
            source: "Workshop",
        },
    },
    BadgeDefinition {
        id: "workshop-seasoned",
        name: "Biscuit Break Baron",
        description: "50 workshop sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: WORKSHOP_ATTENDANCE_OR_PARTICIPANT_CATEGORY_IDS,
            threshold: 50,
            source: "Workshop",
        },
    },
    BadgeDefinition {
        id: "workshop-legend",
        name: "Lanyard Legend",
        description: "100 workshop sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: WORKSHOP_ATTENDANCE_OR_PARTICIPANT_CATEGORY_IDS,
            threshold: 100,
            source: "Workshop",
        },
    },
    BadgeDefinition {
        id: "community-ed-media-friendly-face",
        name: "Friendly Face",
        description: "First Community Ed. and Media sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: COMMUNITY_ED_MEDIA_CATEGORY_IDS,
            threshold: 1,
            source: "Community Ed. & Media",
        },
    },
    BadgeDefinition {
        id: "community-ed-media-community-connector",
        name: "Community Connector",
        description: "10 Community Ed. and Media sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: COMMUNITY_ED_MEDIA_CATEGORY_IDS,
            threshold: 10,
            source: "Community Ed. & Media",
        },
    },
    BadgeDefinition {
        id: "community-ed-media-public-presence",
        name: "Public Presence",
        description: "25 Community Ed. and Media sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: COMMUNITY_ED_MEDIA_CATEGORY_IDS,
            threshold: 25,
            source: "Community Ed. & Media",
        },
    },
    BadgeDefinition {
        id: "community-ed-media-local-legend",
        name: "Local Legend",
        description: "75 Community Ed. and Media sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: COMMUNITY_ED_MEDIA_CATEGORY_IDS,
            threshold: 75,
            source: "Community Ed. & Media",
        },
    },
    BadgeDefinition {
        id: "training-storm-water-ladder-up",
        name: "Ladder Up",
        description: "First Storm and Water training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_STORM_WATER_CATEGORY_IDS,
            threshold: 1,
            source: "Training Storm and Water",
        },
    },
    BadgeDefinition {
        id: "training-storm-water-halfway-up",
        name: "Halfway Up",
        description: "8 Storm and Water training sign-outs: halfway through a course.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_STORM_WATER_CATEGORY_IDS,
            threshold: 8,
            source: "Training Storm and Water",
        },
    },
    BadgeDefinition {
        id: "training-storm-water-tarp-tamer",
        name: "Tarp Tamer",
        description: "15 Storm and Water training sign-outs: a full course.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_STORM_WATER_CATEGORY_IDS,
            threshold: 15,
            source: "Training Storm and Water",
        },
    },
    BadgeDefinition {
        id: "training-storm-water-back-on-the-roof",
        name: "Back on the Roof",
        description: "Came back for another Storm and Water course.",
        tier: "gold",
        rule: BadgeRule::StormWaterCourseBlocks { count: 2 },
    },
    BadgeDefinition {
        id: "hours-clocked-on",
        name: "Clocked On",
        description: "50 hours on site.",
        tier: "starter",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::OnSiteHours,
            threshold: 50,
        },
    },
    BadgeDefinition {
        id: "hours-ton-of-time",
        name: "Ton of Time",
        description: "100 hours on site.",
        tier: "bronze",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::OnSiteHours,
            threshold: 100,
        },
    },
    BadgeDefinition {
        id: "hours-overtime-unpaid",
        name: "Overtime (Unpaid)",
        description: "500 hours on site.",
        tier: "silver",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::OnSiteHours,
            threshold: 500,
        },
    },
    BadgeDefinition {
        id: "hours-golden-hours",
        name: "Golden Hours",
        description: "1,000 hours on site.",
        tier: "gold",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::OnSiteHours,
            threshold: 1000,
        },
    },
    BadgeDefinition {
        id: "habit-weekend-warrior",
        name: "Weekend Warrior",
        description: "25 sign-ins on a Saturday or Sunday.",
        tier: "bronze",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::WeekendCheckIn,
            threshold: 25,
        },
    },
    BadgeDefinition {
        id: "habit-weekend-regular",
        name: "Saturday Specialist",
        description: "100 sign-ins on a Saturday or Sunday.",
        tier: "silver",
        rule: BadgeRule::Counter {
            metric: BadgeMetric::WeekendCheckIn,
            threshold: 100,
        },
    },
    BadgeDefinition {
        id: "support-roles-extra-hands",
        name: "Extra Hands",
        description: "First Support Roles sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: SUPPORT_ROLES_CATEGORY_IDS,
            threshold: 1,
            source: "Support Roles",
        },
    },
    BadgeDefinition {
        id: "support-roles-right-behind-you",
        name: "Right Behind You",
        description: "10 Support Roles sign-outs completed.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: SUPPORT_ROLES_CATEGORY_IDS,
            threshold: 10,
            source: "Support Roles",
        },
    },
    BadgeDefinition {
        id: "support-roles-agency-ally",
        name: "Agency Ally",
        description: "25 Support Roles sign-outs completed.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: SUPPORT_ROLES_CATEGORY_IDS,
            threshold: 25,
            source: "Support Roles",
        },
    },
    BadgeDefinition {
        id: "support-roles-combined-ops",
        name: "Combined Ops",
        description: "50 Support Roles sign-outs completed.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: SUPPORT_ROLES_CATEGORY_IDS,
            threshold: 50,
            source: "Support Roles",
        },
    },
    BadgeDefinition {
        id: "trainer-whiteboard-warrior",
        name: "Whiteboard Warrior",
        description: "10 Trainer or Assessor sign-outs, any discipline.",
        tier: "bronze",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINER_OR_ASSESSOR_CATEGORY_IDS,
            threshold: 10,
            source: "Trainer",
        },
    },
    BadgeDefinition {
        id: "trainer-chalk-dust",
        name: "Chalk Dust",
        description: "50 Trainer or Assessor sign-outs, any discipline.",
        tier: "silver",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINER_OR_ASSESSOR_CATEGORY_IDS,
            threshold: 50,
            source: "Trainer",
        },
    },
    BadgeDefinition {
        id: "trainer-head-of-class",
        name: "Head of Class",
        description: "100 Trainer or Assessor sign-outs, any discipline.",
        tier: "gold",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINER_OR_ASSESSOR_CATEGORY_IDS,
            threshold: 100,
            source: "Trainer",
        },
    },
    BadgeDefinition {
        id: "trainer-full-circle",
        name: "Full Circle",
        description: "Trained others in a discipline you were trained in.",
        tier: "bronze",
        rule: BadgeRule::TrainThenTeach,
    },
    BadgeDefinition {
        id: "trainer-multi-tool",
        name: "Multi-Tool",
        description: "Trainer or Assessor in 5 different disciplines.",
        tier: "silver",
        rule: BadgeRule::TeachingDisciplines { count: 5 },
    },
    BadgeDefinition {
        id: "away-hat-trick",
        name: "Hat Trick",
        description: "Signed in at 3 different units.",
        tier: "passport-stamps",
        rule: BadgeRule::DistinctLocations { count: 3 },
    },
    BadgeDefinition {
        id: "away-unit-hopper",
        name: "Unit Hopper",
        description: "Signed in at 5 different units.",
        tier: "passport-stamps",
        rule: BadgeRule::DistinctLocations { count: 5 },
    },
    BadgeDefinition {
        id: "away-over-the-range",
        name: "Over the Range",
        description: "Signed in 100 km or more from your nearest unit.",
        tier: "bronze",
        rule: BadgeRule::AwayDistance { km: 100 },
    },
    BadgeDefinition {
        id: "away-long-haul",
        name: "Long Haul",
        description: "Signed in 250 km or more from your nearest unit.",
        tier: "silver",
        rule: BadgeRule::AwayDistance { km: 250 },
    },
    BadgeDefinition {
        id: "training-first-aid-patch-job",
        name: "Patch Job",
        description: "First sign-out to First Aid training.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_FIRST_AID_CATEGORY_IDS,
            threshold: 1,
            source: "Training First Aid",
        },
    },
    BadgeDefinition {
        id: "training-chain-saw-cut-above",
        name: "Cut Above",
        description: "First Chain Saw training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_CHAIN_SAW_CATEGORY_IDS,
            threshold: 1,
            source: "Training Chain Saw",
        },
    },
    BadgeDefinition {
        id: "training-drive-behind-the-wheel",
        name: "Behind the Wheel",
        description: "First Drive Operational Vehicles training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_DRIVE_CATEGORY_IDS,
            threshold: 1,
            source: "Training Drive Operational Vehicles",
        },
    },
    BadgeDefinition {
        id: "training-land-search-line-search",
        name: "Line Search",
        description: "First Land Search training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_LAND_SEARCH_CATEGORY_IDS,
            threshold: 1,
            source: "Training Land Search",
        },
    },
    BadgeDefinition {
        id: "training-flood-rescue-making-waves",
        name: "Making Waves",
        description: "First Flood Rescue training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_FLOOD_RESCUE_CATEGORY_IDS,
            threshold: 1,
            source: "Training Flood Rescue",
        },
    },
    BadgeDefinition {
        id: "training-rcr-jaws-ready",
        name: "Jaws Ready",
        description: "First RCR training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_RCR_CATEGORY_IDS,
            threshold: 1,
            source: "Training RCR",
        },
    },
    BadgeDefinition {
        id: "training-aiims-chain-of-command",
        name: "Chain of Command",
        description: "First AIIMS training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_AIIMS_CATEGORY_IDS,
            threshold: 1,
            source: "Training AIIMS",
        },
    },
    BadgeDefinition {
        id: "training-vr-going-vertical",
        name: "Going Vertical",
        description: "First VR training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_VR_CATEGORY_IDS,
            threshold: 1,
            source: "Training VR",
        },
    },
    BadgeDefinition {
        id: "training-map-nav-true-north",
        name: "True North",
        description: "First Map and Navigation training sign-out.",
        tier: "starter",
        rule: BadgeRule::CategorySignOutAny {
            category_ids: TRAINING_MAP_NAV_CATEGORY_IDS,
            threshold: 1,
            source: "Training Map and Navigation",
        },
    },
    BadgeDefinition {
        id: "easter-just-five-minutes",
        name: "Just Five Minutes",
        description: "Session under 5 minutes.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-midnight-oil",
        name: "Midnight Oil",
        description: "Session ended after midnight.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-coffee-powered",
        name: "Coffee Powered",
        description: "3-day pre-7am sign-in streak completed.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-habit-formed",
        name: "Habit Formed",
        description: "12-week sign-in streak completed.",
        tier: "bronze",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-forgot-my-password",
        name: "Forgot My Password",
        description: "Returned after 6 months.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
    BadgeDefinition {
        id: "easter-spooky-shift",
        name: "Spooky Shift",
        description: "Sign out on Halloween.",
        tier: "wildcard",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 10, day: 31 },
    },
    BadgeDefinition {
        id: "easter-countdown-crew",
        name: "Countdown Crew",
        description: "Sign out on New Year's Eve.",
        tier: "wildcard",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 12, day: 31 },
    },
    BadgeDefinition {
        id: "easter-leap-of-faith",
        name: "Leap of Faith",
        description: "Sign out on 29 February.",
        tier: "wildcard",
        rule: BadgeRule::FixedDatePublicHolidaySignOut { month: 2, day: 29 },
    },
    BadgeDefinition {
        id: "easter-unlucky-for-some",
        name: "Unlucky for Some",
        description: "Sign out on a Friday the 13th.",
        tier: "wildcard",
        rule: BadgeRule::FridayThe13thSignOut,
    },
    BadgeDefinition {
        id: "easter-all-rounder",
        name: "All-Rounder",
        description: "Signed out to training, an operational role, community ed and admin or maintenance.",
        tier: "wildcard",
        rule: BadgeRule::AllRounder,
    },
    BadgeDefinition {
        id: "easter-iron-shift",
        name: "Iron Shift",
        description: "A single sign-in lasting 12 to 24 hours.",
        tier: "wildcard",
        rule: BadgeRule::Manual,
    },
];

pub(super) fn badge_definition_by_id(id: &str) -> Option<BadgeDefinition> {
    BADGE_DEFINITIONS.iter().copied().find(|d| d.id == id)
}
