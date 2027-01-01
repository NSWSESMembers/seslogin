//! The activity categories badges count, and the disciplines members teach in.

pub(super) const TRAINING_PIARO_CATEGORY_IDS: &[&str] = &["OB9oatj3InVH"];
pub(super) const TRAINING_OPERATE_COMMS_CATEGORY_IDS: &[&str] = &["FTxxoiet5j42"];
pub(super) const TRAINING_FIELD_CORE_SKILLS_CATEGORY_IDS: &[&str] = &["u6kQTDAj4BbU"];
pub(super) const TRAINING_TRAFFIC_SAFETY_CATEGORY_IDS: &[&str] = &["IZHsBlJsip7y"];
pub(super) const TRAINING_OTHER_CATEGORY_IDS: &[&str] = &["rohwW8dkppNz"];
pub(super) const TRAINER_PIARO_CATEGORY_IDS: &[&str] = &["qgs9Xs1hSTDL"];
pub(super) const TRAINER_OPERATE_COMMS_CATEGORY_IDS: &[&str] = &["2hPheSGKMo0A"];

// The single Storm and Water category was split into Ground and Heights in
// September 2026; the old one is disabled but still holds the history.
pub(super) const TRAINER_STORM_WATER_CATEGORY_IDS: &[&str] = &[
    "iDmbliqZlKMw", // Storm & Water (disabled)
    "diTqk82vnZxc", // Storm & Water: Ground
    "oqYjg2M9LKEl", // Storm & Water: Heights
];

// Split into Ground and Heights in September 2026, like the trainer categories.
pub(super) const TRAINING_STORM_WATER_CATEGORY_IDS: &[&str] = &[
    "wXd1O7sNLChh", // Training - Storm & Water
    "a4nhHUkrXFEH", // Training - Storm & Water: Ground
    "cQ8raY24VoPt", // Training - Storm & Water: Heights
];

pub(super) const SUPPORT_ROLES_CATEGORY_IDS: &[&str] = &[
    "7H8xiXLBw7MQ", // Support Roles - Assist Ambulance
    "mvpBB7QcroPB", // Support Roles - Assist Police
    "9GMIshTceGQT", // Support Roles - Assist RFS
    "Ktb4luVUcehq", // Support Roles - Bushfire support
    "CyQwwbwOqSVs", // Support Roles - Earthquake
    "zQRd0ST1pHnp", // Support Roles - First Responder
    "XFpiD4vS7fNi", // Support Roles - Land Search
    "3hhECO26czRF", // Support Roles - Search
    "rjrngI122qrh", // Support Roles - Search - Evidence
    "CUyTMZhXshDS", // Support Roles - USAR
];

// Every category where the member taught or assessed others, any discipline.
pub(super) const TRAINER_OR_ASSESSOR_CATEGORY_IDS: &[&str] = &[
    "J3RGjXDQim1v", // Assessor - 4WD
    "FzHtdFLZy3Nl", // Assessor - AIIMS
    "fGqoVDquP0EP", // Assessor - Assessor (old)
    "sM3Qi8VtInuL", // Assessor - Beacon
    "1RwtdwX3JGc6", // Assessor - Chain Saw
    "YjgiQmgP7IAx", // Assessor - Critical Incident Support
    "PpugLj0p7EGr", // Assessor - Drive Operational Vehicles
    "lO7YmMpXj3Xu", // Assessor - Field Core Skills
    "obMaRo09LtmW", // Assessor - First Aid
    "Iki2svFjFU48", // Assessor - Fit for Role
    "8laRD0BMm5vc", // Assessor - Flood Boat
    "KoF18gOkiFM3", // Assessor - Flood Rescue: In Water
    "hj9KzuwFbM13", // Assessor - Flood Rescue: Land Based
    "5deKL3XPdfgN", // Assessor - Flood Rescue: On Water
    "JwQIf2BsuSuW", // Assessor - Fundamentals
    "QxvJp8w9GQb4", // Assessor - General Rescue
    "Sptu5z1uHT3j", // Assessor - HCV: Logistics
    "lD2ApJFJNgbd", // Assessor - HCV: Operational
    "KSYEZhqFOsXz", // Assessor - Induction
    "NcjHY3oJ3O7R", // Assessor - Industrial & Domestic Rescue
    "NEh5XLQptyUU", // Assessor - Job Ready
    "KWU2BCxSXms0", // Assessor - Land Search
    "MLj55OZs9zZQ", // Assessor - Large Animal Rescue
    "ODmjOAZANjlC", // Assessor - Maintain Team Safety
    "6QFlxZROgoQl", // Assessor - Map & Navigation
    "A2XvF62XdCcE", // Assessor - Map Reading
    "C4XmDopYEFwg", // Assessor - Navigation
    "Y5U7nkss3YAR", // Assessor - Operate Comms. Equip.
    "UOEIfufGm0CW", // Assessor - PIARO
    "8kJBD0LHgqFr", // Assessor - RCR
    "YcW1zHz3dD79", // Assessor - Remote Search
    "7OvMSXibYs3z", // Assessor - Storm & Water
    "TDK8NAUXx2e5", // Assessor - Storm & Water: Ground
    "dCiJLtDOzm9n", // Assessor - Storm & Water: Heights
    "iacUn4eOC9lp", // Assessor - Swift Water Rescue
    "5iKzI7fMcnCl", // Assessor - Traffic Safety
    "TiruXst14mbp", // Assessor - USAR
    "Bsp6gvf5OMpL", // Assessor - VR
    "Yo8p9M4kCdTO", // Assessor - Vehicle Driving
    "QpfOPIpeZw3e", // Trainer - 4WD
    "frU0zHKQm84n", // Trainer - AIIMS
    "V3cOiC45Oist", // Trainer - Beacon
    "2K3cfNuoTBYB", // Trainer - Chain Saw
    "1VRot6gzgW7c", // Trainer - Critical Incident Support
    "XPzg5TODlRd6", // Trainer - Drive Operational Vehicles
    "k1ZvM6M1Y793", // Trainer - Field Core Skills
    "7gmFiRLfnB9k", // Trainer - First Aid
    "EXhm0fqWJCiF", // Trainer - Fit for Role
    "KCTijlBmkTis", // Trainer - Flood Boat
    "EnXtbYiMUD3g", // Trainer - Flood Rescue: In Water
    "AKinZhtlbvL1", // Trainer - Flood Rescue: Land Based
    "z4HrmoDyzpfh", // Trainer - Flood Rescue: On Water
    "Y5ZETL8ZvpPr", // Trainer - Fundamentals
    "mLS5y13rviWd", // Trainer - HCV: Logistics
    "dZI5ChtSALlV", // Trainer - HCV: Operational
    "kFn9u1x04Mfp", // Trainer - Industrial & Domestic Rescue
    "Nk5azjGAsk0R", // Trainer - Job Ready
    "ICKlc0A7MjB8", // Trainer - Land Search
    "baSX02PJul3U", // Trainer - Large Animal Rescue
    "nT68nwU6z9RO", // Trainer - Maintain Team Safety
    "xfqtWeU35pxp", // Trainer - Map & Navigation
    "H31i8o2NHcnq", // Trainer - Map Reading
    "gnEdJKNllXys", // Trainer - Navigation
    "2hPheSGKMo0A", // Trainer - Operate Comms. Equip.
    "LooCgpp67kFc", // Trainer - Other
    "qgs9Xs1hSTDL", // Trainer - PIARO
    "SOiIjTV9Jmow", // Trainer - RCR
    "iDmbliqZlKMw", // Trainer - Storm & Water
    "diTqk82vnZxc", // Trainer - Storm & Water: Ground
    "oqYjg2M9LKEl", // Trainer - Storm & Water: Heights
    "mmizimV8RGEb", // Trainer - Swift Water Rescue
    "7H2Dou6jMtrs", // Trainer - Traffic Safety
    "zWHSfewJRzyg", // Trainer - Trainer (old)
    "B2nP2FfkxfIg", // Trainer - USAR
    "MiJ9l7SqCDr4", // Trainer - VR
    "b8gKkgUH5kEd", // Trainer - Vehicle Driving
    "d9HwjeSDFxf7", // Workshop - Trainer - 4WD
    "odLkV3XCPOu0", // Workshop - Trainer - AIIMS
    "BwI6H9yQB7q8", // Workshop - Trainer - Admin
    "3YGnFoZX0WaH", // Workshop - Trainer - Beacon
    "xIJbGAJvzkUF", // Workshop - Trainer - Chain Saw
    "P5VfddCKN1cN", // Workshop - Trainer - Combat
    "piYtp3ePWdPO", // Workshop - Trainer - Critical Incident Support
    "9D5082BTEu6I", // Workshop - Trainer - Drive Operational Vehicles
    "LxphpIZFAXnF", // Workshop - Trainer - Field Core Skills
    "dEfSFXJ3JZ8x", // Workshop - Trainer - First Aid
    "fSqCW6NDuaZ4", // Workshop - Trainer - Flood Boat
    "oG2K4hfdXDWQ", // Workshop - Trainer - Flood Rescue: In Water
    "d51eXzmfIuXm", // Workshop - Trainer - Flood Rescue: Land Based
    "DQR24Sl5Zs25", // Workshop - Trainer - Flood Rescue: On Water
    "oJBfuHvRCuOa", // Workshop - Trainer - Fundamentals
    "w4qQnuEEmudR", // Workshop - Trainer - HCV: Logistics
    "IqGj5X3nt3UX", // Workshop - Trainer - HCV: Operational
    "DZWgLGSX8MqH", // Workshop - Trainer - Industrial & Domestic Rescue
    "TD0Jx573gvu4", // Workshop - Trainer - Job Ready
    "jpFAvdc0oWhp", // Workshop - Trainer - Land Search
    "SYalliqM4bVy", // Workshop - Trainer - Large Animal Rescue
    "CN1FKIHb9YaV", // Workshop - Trainer - Maintain Team Safety
    "ZLRHFadlZ56G", // Workshop - Trainer - Map & Navigation
    "026wm7XnCZ9Y", // Workshop - Trainer - Navigation
    "Af82dlFtLwTV", // Workshop - Trainer - OH&S
    "hFQ3A4o2qFPq", // Workshop - Trainer - Operate Comms. Equip.
    "khQ3BnnpebpZ", // Workshop - Trainer - Operation Centre
    "p0vRqFeoQ5uP", // Workshop - Trainer - Other
    "mjz48eIkDO3X", // Workshop - Trainer - PIARO
    "F7qbkbbWPQF7", // Workshop - Trainer - RCR
    "jglow9sXOWy9", // Workshop - Trainer - Scenario Setup
    "wt646enF5jlq", // Workshop - Trainer - Storm & Water
    "i8tDOYEFstSy", // Workshop - Trainer - Storm & Water: Ground
    "Q2QydIou53oo", // Workshop - Trainer - Storm & Water: Heights
    "6K2muMRCL5qF", // Workshop - Trainer - Swift Water Rescue
    "2TgPkvR7rc7s", // Workshop - Trainer - Traffic Safety
    "WlyrCxgloooJ", // Workshop - Trainer - USAR
    "851qu7WSFxxI", // Workshop - Trainer - VR
];

pub(super) const TRAINING_FLOOD_RESCUE_CATEGORY_IDS: &[&str] = &[
    "Sam5VHGJHiK9", // Training - Flood Rescue: In Water
    "Na5anfu2SjxY", // Training - Flood Rescue: Land Based
    "aMNwgsYk8hwA", // Training - Flood Rescue: On Water
];

pub(super) const TRAINING_FIRST_AID_CATEGORY_IDS: &[&str] = &["mbkLfxuoDyzT"];
pub(super) const TRAINING_CHAIN_SAW_CATEGORY_IDS: &[&str] = &["aW7d1yFParRV"];
pub(super) const TRAINING_DRIVE_CATEGORY_IDS: &[&str] = &["zBlDlNOZ82zS"];
pub(super) const TRAINING_LAND_SEARCH_CATEGORY_IDS: &[&str] = &["yvw0CgIIwxcv"];
pub(super) const TRAINING_RCR_CATEGORY_IDS: &[&str] = &["HLdLk5jkxtns"];
pub(super) const TRAINING_AIIMS_CATEGORY_IDS: &[&str] = &["RX2bfpU6ppvV"];
pub(super) const TRAINING_VR_CATEGORY_IDS: &[&str] = &["ttkcxzz4zoSb"];
pub(super) const TRAINING_MAP_NAV_CATEGORY_IDS: &[&str] = &["62ps1a9wv19I"];

#[derive(Clone, Copy)]
pub(super) struct TeachingDiscipline {
    pub(super) teaching: &'static [&'static str],
    pub(super) training: &'static [&'static str],
}

/// Every category for teaching or assessing, across all the disciplines: what The Chalk
/// trophy counts.
pub fn teaching_category_ids() -> impl Iterator<Item = &'static str> {
    TEACHING_DISCIPLINES
        .iter()
        .flat_map(|discipline| discipline.teaching.iter().copied())
}

// Each discipline members teach in, with the categories for teaching or assessing it
// and for being trained in it. Storm & Water's Ground and Heights splits fold into
// Storm & Water, whose old category holds the history.
pub(super) const TEACHING_DISCIPLINES: &[TeachingDiscipline] = &[
    TeachingDiscipline {
        teaching: &[
            "J3RGjXDQim1v", // Assessor - 4WD
            "QpfOPIpeZw3e", // Trainer - 4WD
            "d9HwjeSDFxf7", // Workshop - Trainer - 4WD
        ],
        training: &[
            "8AiMdj11uQyN", // Training - 4WD
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "FzHtdFLZy3Nl", // Assessor - AIIMS
            "frU0zHKQm84n", // Trainer - AIIMS
            "odLkV3XCPOu0", // Workshop - Trainer - AIIMS
        ],
        training: &[
            "RX2bfpU6ppvV", // Training - AIIMS
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "BwI6H9yQB7q8", // Workshop - Trainer - Admin
        ],
        training: &[
            "AnTds4h0UskW", // Training - Admin
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "sM3Qi8VtInuL", // Assessor - Beacon
            "V3cOiC45Oist", // Trainer - Beacon
            "3YGnFoZX0WaH", // Workshop - Trainer - Beacon
        ],
        training: &[
            "LEnc4hCVnidW", // Training - Beacon
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "1RwtdwX3JGc6", // Assessor - Chain Saw
            "2K3cfNuoTBYB", // Trainer - Chain Saw
            "xIJbGAJvzkUF", // Workshop - Trainer - Chain Saw
        ],
        training: &[
            "aW7d1yFParRV", // Training - Chain Saw
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "P5VfddCKN1cN", // Workshop - Trainer - Combat
        ],
        training: &[
            "JA1TCOM8d98G", // Training - Combat
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "YjgiQmgP7IAx", // Assessor - Critical Incident Support
            "1VRot6gzgW7c", // Trainer - Critical Incident Support
            "piYtp3ePWdPO", // Workshop - Trainer - Critical Incident Support
        ],
        training: &[
            "ShqXWGVX0v5X", // Training - Critical Incident Support
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "PpugLj0p7EGr", // Assessor - Drive Operational Vehicles
            "XPzg5TODlRd6", // Trainer - Drive Operational Vehicles
            "9D5082BTEu6I", // Workshop - Trainer - Drive Operational Vehicles
        ],
        training: &[
            "zBlDlNOZ82zS", // Training - Drive Operational Vehicles
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "lO7YmMpXj3Xu", // Assessor - Field Core Skills
            "k1ZvM6M1Y793", // Trainer - Field Core Skills
            "LxphpIZFAXnF", // Workshop - Trainer - Field Core Skills
        ],
        training: &[
            "u6kQTDAj4BbU", // Training - Field Core Skills
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "obMaRo09LtmW", // Assessor - First Aid
            "7gmFiRLfnB9k", // Trainer - First Aid
            "dEfSFXJ3JZ8x", // Workshop - Trainer - First Aid
        ],
        training: &[
            "mbkLfxuoDyzT", // Training - First Aid
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "Iki2svFjFU48", // Assessor - Fit for Role
            "EXhm0fqWJCiF", // Trainer - Fit for Role
        ],
        training: &[
            "V4dyh0T2vjfd", // Training - Fit for Role
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "8laRD0BMm5vc", // Assessor - Flood Boat
            "KCTijlBmkTis", // Trainer - Flood Boat
            "fSqCW6NDuaZ4", // Workshop - Trainer - Flood Boat
        ],
        training: &[
            "kqCWsfdEnVKo", // Training - Flood Boat
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "KoF18gOkiFM3", // Assessor - Flood Rescue: In Water
            "EnXtbYiMUD3g", // Trainer - Flood Rescue: In Water
            "oG2K4hfdXDWQ", // Workshop - Trainer - Flood Rescue: In Water
        ],
        training: &[
            "Sam5VHGJHiK9", // Training - Flood Rescue: In Water
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "hj9KzuwFbM13", // Assessor - Flood Rescue: Land Based
            "AKinZhtlbvL1", // Trainer - Flood Rescue: Land Based
            "d51eXzmfIuXm", // Workshop - Trainer - Flood Rescue: Land Based
        ],
        training: &[
            "Na5anfu2SjxY", // Training - Flood Rescue: Land Based
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "5deKL3XPdfgN", // Assessor - Flood Rescue: On Water
            "z4HrmoDyzpfh", // Trainer - Flood Rescue: On Water
            "DQR24Sl5Zs25", // Workshop - Trainer - Flood Rescue: On Water
        ],
        training: &[
            "aMNwgsYk8hwA", // Training - Flood Rescue: On Water
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "JwQIf2BsuSuW", // Assessor - Fundamentals
            "Y5ZETL8ZvpPr", // Trainer - Fundamentals
            "oJBfuHvRCuOa", // Workshop - Trainer - Fundamentals
        ],
        training: &[
            "jZCZLNtgatH0", // Training - Fundamentals
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "QxvJp8w9GQb4", // Assessor - General Rescue
        ],
        training: &[],
    },
    TeachingDiscipline {
        teaching: &[
            "Sptu5z1uHT3j", // Assessor - HCV: Logistics
            "mLS5y13rviWd", // Trainer - HCV: Logistics
            "w4qQnuEEmudR", // Workshop - Trainer - HCV: Logistics
        ],
        training: &[
            "y9NOZQK71qKn", // Training - HCV: Logistics
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "lD2ApJFJNgbd", // Assessor - HCV: Operational
            "dZI5ChtSALlV", // Trainer - HCV: Operational
            "IqGj5X3nt3UX", // Workshop - Trainer - HCV: Operational
        ],
        training: &[
            "zR3BbJ5qzVkD", // Training - HCV: Operational
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "KSYEZhqFOsXz", // Assessor - Induction
        ],
        training: &[],
    },
    TeachingDiscipline {
        teaching: &[
            "NcjHY3oJ3O7R", // Assessor - Industrial & Domestic Rescue
            "kFn9u1x04Mfp", // Trainer - Industrial & Domestic Rescue
            "DZWgLGSX8MqH", // Workshop - Trainer - Industrial & Domestic Rescue
        ],
        training: &[
            "NruR2qQJBBmP", // Training - Industrial & Domestic Rescue
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "NEh5XLQptyUU", // Assessor - Job Ready
            "Nk5azjGAsk0R", // Trainer - Job Ready
            "TD0Jx573gvu4", // Workshop - Trainer - Job Ready
        ],
        training: &[
            "JxJaXiWKdJOs", // Training - Job Ready
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "KWU2BCxSXms0", // Assessor - Land Search
            "ICKlc0A7MjB8", // Trainer - Land Search
            "jpFAvdc0oWhp", // Workshop - Trainer - Land Search
        ],
        training: &[
            "yvw0CgIIwxcv", // Training - Land Search
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "MLj55OZs9zZQ", // Assessor - Large Animal Rescue
            "baSX02PJul3U", // Trainer - Large Animal Rescue
            "SYalliqM4bVy", // Workshop - Trainer - Large Animal Rescue
        ],
        training: &[
            "0iTKaUHjMxi2", // Training - Large Animal Rescue
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "ODmjOAZANjlC", // Assessor - Maintain Team Safety
            "nT68nwU6z9RO", // Trainer - Maintain Team Safety
            "CN1FKIHb9YaV", // Workshop - Trainer - Maintain Team Safety
        ],
        training: &[
            "wUF3cjnnoNrf", // Training - Maintain Team Safety
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "6QFlxZROgoQl", // Assessor - Map & Navigation
            "xfqtWeU35pxp", // Trainer - Map & Navigation
            "ZLRHFadlZ56G", // Workshop - Trainer - Map & Navigation
        ],
        training: &[
            "62ps1a9wv19I", // Training - Map & Navigation
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "A2XvF62XdCcE", // Assessor - Map Reading
            "H31i8o2NHcnq", // Trainer - Map Reading
        ],
        training: &[],
    },
    TeachingDiscipline {
        teaching: &[
            "C4XmDopYEFwg", // Assessor - Navigation
            "gnEdJKNllXys", // Trainer - Navigation
            "026wm7XnCZ9Y", // Workshop - Trainer - Navigation
        ],
        training: &[
            "a5pfMCPKt3oV", // Training - Navigation
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "Af82dlFtLwTV", // Workshop - Trainer - OH&S
        ],
        training: &[
            "Z8An9yDaTBUJ", // Training - OH&S
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "Y5U7nkss3YAR", // Assessor - Operate Comms. Equip.
            "2hPheSGKMo0A", // Trainer - Operate Comms. Equip.
            "hFQ3A4o2qFPq", // Workshop - Trainer - Operate Comms. Equip.
        ],
        training: &[
            "FTxxoiet5j42", // Training - Operate Comms. Equip.
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "khQ3BnnpebpZ", // Workshop - Trainer - Operation Centre
        ],
        training: &[
            "SvkD0jBQ2hRw", // Training - Operation Centre
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "LooCgpp67kFc", // Trainer - Other
            "p0vRqFeoQ5uP", // Workshop - Trainer - Other
        ],
        training: &[
            "rohwW8dkppNz", // Training - Other
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "UOEIfufGm0CW", // Assessor - PIARO
            "qgs9Xs1hSTDL", // Trainer - PIARO
            "mjz48eIkDO3X", // Workshop - Trainer - PIARO
        ],
        training: &[
            "OB9oatj3InVH", // Training - PIARO
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "8kJBD0LHgqFr", // Assessor - RCR
            "SOiIjTV9Jmow", // Trainer - RCR
            "F7qbkbbWPQF7", // Workshop - Trainer - RCR
        ],
        training: &[
            "HLdLk5jkxtns", // Training - RCR
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "YcW1zHz3dD79", // Assessor - Remote Search
        ],
        training: &[],
    },
    TeachingDiscipline {
        teaching: &[
            "jglow9sXOWy9", // Workshop - Trainer - Scenario Setup
        ],
        training: &[
            "Pjl8xHTwJ0yT", // Training - Scenario Setup
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "7OvMSXibYs3z", // Assessor - Storm & Water
            "TDK8NAUXx2e5", // Assessor - Storm & Water: Ground
            "dCiJLtDOzm9n", // Assessor - Storm & Water: Heights
            "iDmbliqZlKMw", // Trainer - Storm & Water
            "diTqk82vnZxc", // Trainer - Storm & Water: Ground
            "oqYjg2M9LKEl", // Trainer - Storm & Water: Heights
            "wt646enF5jlq", // Workshop - Trainer - Storm & Water
            "i8tDOYEFstSy", // Workshop - Trainer - Storm & Water: Ground
            "Q2QydIou53oo", // Workshop - Trainer - Storm & Water: Heights
        ],
        training: &[
            "wXd1O7sNLChh", // Training - Storm & Water
            "a4nhHUkrXFEH", // Training - Storm & Water: Ground
            "cQ8raY24VoPt", // Training - Storm & Water: Heights
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "iacUn4eOC9lp", // Assessor - Swift Water Rescue
            "mmizimV8RGEb", // Trainer - Swift Water Rescue
            "6K2muMRCL5qF", // Workshop - Trainer - Swift Water Rescue
        ],
        training: &[
            "fN1tYIK6Z2Tg", // Training - Swift Water Rescue
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "5iKzI7fMcnCl", // Assessor - Traffic Safety
            "7H2Dou6jMtrs", // Trainer - Traffic Safety
            "2TgPkvR7rc7s", // Workshop - Trainer - Traffic Safety
        ],
        training: &[
            "IZHsBlJsip7y", // Training - Traffic Safety
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "TiruXst14mbp", // Assessor - USAR
            "B2nP2FfkxfIg", // Trainer - USAR
            "WlyrCxgloooJ", // Workshop - Trainer - USAR
        ],
        training: &[
            "YNAcvH3HtjdU", // Training - USAR
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "Bsp6gvf5OMpL", // Assessor - VR
            "MiJ9l7SqCDr4", // Trainer - VR
            "851qu7WSFxxI", // Workshop - Trainer - VR
        ],
        training: &[
            "ttkcxzz4zoSb", // Training - VR
        ],
    },
    TeachingDiscipline {
        teaching: &[
            "Yo8p9M4kCdTO", // Assessor - Vehicle Driving
            "b8gKkgUH5kEd", // Trainer - Vehicle Driving
        ],
        training: &[],
    },
];

pub(super) const ALL_TRAINING_CATEGORY_IDS: &[&str] = &[
    "8AiMdj11uQyN", // Training - 4WD
    "RX2bfpU6ppvV", // Training - AIIMS
    "AnTds4h0UskW", // Training - Admin
    "LEnc4hCVnidW", // Training - Beacon
    "aW7d1yFParRV", // Training - Chain Saw
    "JA1TCOM8d98G", // Training - Combat
    "ShqXWGVX0v5X", // Training - Critical Incident Support
    "zBlDlNOZ82zS", // Training - Drive Operational Vehicles
    "u6kQTDAj4BbU", // Training - Field Core Skills
    "mbkLfxuoDyzT", // Training - First Aid
    "V4dyh0T2vjfd", // Training - Fit for Role
    "kqCWsfdEnVKo", // Training - Flood Boat
    "Sam5VHGJHiK9", // Training - Flood Rescue: In Water
    "Na5anfu2SjxY", // Training - Flood Rescue: Land Based
    "aMNwgsYk8hwA", // Training - Flood Rescue: On Water
    "jZCZLNtgatH0", // Training - Fundamentals
    "y9NOZQK71qKn", // Training - HCV: Logistics
    "zR3BbJ5qzVkD", // Training - HCV: Operational
    "NruR2qQJBBmP", // Training - Industrial & Domestic Rescue
    "JxJaXiWKdJOs", // Training - Job Ready
    "yvw0CgIIwxcv", // Training - Land Search
    "0iTKaUHjMxi2", // Training - Large Animal Rescue
    "wUF3cjnnoNrf", // Training - Maintain Team Safety
    "62ps1a9wv19I", // Training - Map & Navigation
    "a5pfMCPKt3oV", // Training - Navigation
    "Z8An9yDaTBUJ", // Training - OH&S
    "FTxxoiet5j42", // Training - Operate Comms. Equip.
    "SvkD0jBQ2hRw", // Training - Operation Centre
    "rohwW8dkppNz", // Training - Other
    "OB9oatj3InVH", // Training - PIARO
    "HLdLk5jkxtns", // Training - RCR
    "Pjl8xHTwJ0yT", // Training - Scenario Setup
    "wXd1O7sNLChh", // Training - Storm & Water
    "a4nhHUkrXFEH", // Training - Storm & Water: Ground
    "cQ8raY24VoPt", // Training - Storm & Water: Heights
    "fN1tYIK6Z2Tg", // Training - Swift Water Rescue
    "IZHsBlJsip7y", // Training - Traffic Safety
    "YNAcvH3HtjdU", // Training - USAR
    "ttkcxzz4zoSb", // Training - VR
];

pub(super) const OPERATIONAL_CATEGORY_IDS: &[&str] = &[
    "bi3X5omY9NS5", // Accredited Rescue Role - Animal
    "fd3U3fXOIBqA", // Accredited Rescue Role - Flood
    "o3tOhfsOgFmY", // Accredited Rescue Role - Flood Boat
    "kRVkibutOxMf", // Accredited Rescue Role - General
    "cf9AnZsuMLxg", // Accredited Rescue Role - RCR
    "3Qnl53IQTywx", // Accredited Rescue Role - Swift Water Rescue
    "Oc8kSgyTtWaW", // Accredited Rescue Role - VR
    "INAO3KzDT9vA", // Combat Roles - Coastal Erosion
    "pHuVGi6JHXK8", // Combat Roles - Flood
    "CsaTqfcTq2Bg", // Combat Roles - Flood Boat Rescue
    "efo7JlKhA1XE", // Combat Roles - Flood Ops. (Non Rescue)
    "EncbZIFXI7E4", // Combat Roles - Flood Rescue (SWR)
    "lWQYWv8QkZ2P", // Combat Roles - Operations
    "Xu7e3YQO2L91", // Combat Roles - Storm
    "xjJxcDFUQtRM", // Combat Roles - Tsunami
    "OT8eJ08iLMmU", // Combat Roles - Tsunami Land Inundation
    "0sPhRm9JteVI", // Combat Roles - Tsunami Watch
    "f3ZNT0A0fLCt", // Combat Roles - Tsunami Water Inundation
    "7H8xiXLBw7MQ", // Support Roles - Assist Ambulance
    "mvpBB7QcroPB", // Support Roles - Assist Police
    "9GMIshTceGQT", // Support Roles - Assist RFS
    "Ktb4luVUcehq", // Support Roles - Bushfire support
    "CyQwwbwOqSVs", // Support Roles - Earthquake
    "zQRd0ST1pHnp", // Support Roles - First Responder
    "XFpiD4vS7fNi", // Support Roles - Land Search
    "3hhECO26czRF", // Support Roles - Search
    "rjrngI122qrh", // Support Roles - Search - Evidence
    "CUyTMZhXshDS", // Support Roles - USAR
];

pub(super) const ADMIN_OR_MAINTENANCE_CATEGORY_IDS: &[&str] = &[
    "iP1cxp6Oygoc", // Other - Administration
    "ouXC4etC8lxy", // Other - Administration - Training
    "u25bkFaIRr6I", // Other - Administration Operations
    "MBaJJzYArrxi", // Other - Maintenance - Building/Land
    "ly9uPGjoundF", // Other - Maintenance - Equipment
];

pub(super) const MAINTENANCE_EQUIPMENT_CATEGORY_IDS: &[&str] = &["ly9uPGjoundF"];
pub(super) const UNIT_MEETING_MUSTER_CATEGORY_IDS: &[&str] = &["6uFM5NP8o1x8"];
pub(super) const ATTEND_EXERCISE_SES_CATEGORY_IDS: &[&str] = &["ifc9uKYAb0ZS"];

pub(super) const ACCREDITED_RESCUE_ROLE_CATEGORY_IDS: &[&str] = &[
    "bi3X5omY9NS5", // Animal
    "kRVkibutOxMf", // General
    "cf9AnZsuMLxg", // RCR
    "Oc8kSgyTtWaW", // VR
    "o3tOhfsOgFmY", // Flood Boat
    "3Qnl53IQTywx", // Swift Water Rescue
];

pub(super) const COMMUNITY_ED_MEDIA_CATEGORY_IDS: &[&str] = &[
    "KXtlOo98bObA",
    "rGYuRYgXQzRV",
    "hMmClDnyg0dv",
    "Ppuzi8VftNLX",
    "CcrrFs5F3Wiu",
    "m61kz8bUD3Rp",
];

pub(super) const WORKSHOP_ATTENDANCE_OR_PARTICIPANT_CATEGORY_IDS: &[&str] = &[
    "tbOiiUjRMoPt", // Attend Workshop
    "4lZGhOrMrlWP", // Workshop - Participant - 4WD
    "BsNMfg0H1ehM",
    "9QAT5P6XUtNm",
    "U0MLm7gDswuw",
    "k3x1DxFKkyud",
    "9aa2PtkuBFvn",
    "XIHxrXjIYrng",
    "CUgFJ4ptVKXH",
    "21SBuA68LrOo",
    "0hXmBudbE3O5",
    "y16O40k72vyn",
    "lrBgqf7hQxK4",
    "nzB9BL6H2i4J",
    "Fu6jyPNi47VY",
    "HuvLjJxpFfdQ",
    "U0gcnQnyiswr",
    "Zge0zDSL33hg",
    "lAXGAJcr6KS4",
    "MLe9eJfdpdu8",
    "ePXbmCmEqDcj",
    "Mhs2RTTkKN2E",
    "4g7eGWgLgIZq",
    "JezbhsjjyGnn",
    "vfVK5zphDjom",
    "uG7rv8C5n5Uj",
];
