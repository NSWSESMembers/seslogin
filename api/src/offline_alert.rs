//! Offline alerts: emailing the people a unit's Admins chose when one of its kiosks
//! stops checking in. This module holds the rules both the settings and the worker
//! apply, so the two can't disagree about which thresholds a kiosk may have or who may
//! be emailed about it.
//!
//! A kiosk's `last_contact` normally lags by at most its longest check-in gap, and a
//! threshold must leave at least 5 minutes beyond that:
//!
//! - **prod**: with realtime connected a kiosk checks in every 15 min ±10%, so up to
//!   about 16.5 min (a failed check-in is retried within 2 min).
//! - **preprod**: every 2 min ±10%, but `last_contact` is written at most once every
//!   5 min (`LAST_CONTACT_REFRESH_SECS`), so up to about 7.5 min.
//!
//! Which applies comes from the kiosk's own last report (`client_info.env`), a missing
//! one counting as prod, so a kiosk that moves from preprod to prod with 15 min saved is
//! treated as 30 min.

use crate::db::{Session, User};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

/// The thresholds a kiosk running on preprod may have. The shorter minimum is there so
/// a bad push to preprod, where two units' kiosks get each release first, is noticed
/// quickly.
pub const PREPROD_THRESHOLDS: &[u64] = &[15 * MINUTE, 30 * MINUTE, HOUR, 4 * HOUR, 24 * HOUR];

/// The thresholds a kiosk running anywhere else (prod, or not reported) may have.
pub const PROD_THRESHOLDS: &[u64] = &[30 * MINUTE, HOUR, 4 * HOUR, 24 * HOUR];

/// The most people one kiosk's alerts can go to.
pub const MAX_RECIPIENTS: usize = 20;

/// Whether the kiosk last said it was running the preprod build. Anything else,
/// including never having said, counts as prod: the longer minimum is the safe side.
pub fn runs_on_preprod(session: &Session) -> bool {
    session
        .client_info
        .as_ref()
        .and_then(|info| info.env.as_deref())
        == Some("preprod")
}

/// The thresholds this kiosk may be given, shortest first. The first is the default.
pub fn thresholds(session: &Session) -> &'static [u64] {
    if runs_on_preprod(session) {
        PREPROD_THRESHOLDS
    } else {
        PROD_THRESHOLDS
    }
}

/// The threshold a kiosk with none chosen gets: the shortest it may have.
pub fn default_after_secs(session: &Session) -> u64 {
    thresholds(session)[0]
}

/// How long since `last_contact` before this kiosk counts as offline, as alerting
/// applies it now: the chosen threshold, or the default, raised to the minimum for
/// wherever the kiosk runs now.
pub fn effective_after_secs(session: &Session) -> u64 {
    let minimum = default_after_secs(session);
    session
        .offline_alert
        .after_secs
        .map_or(minimum, |chosen| chosen.max(minimum))
}

/// Whether `user` may be chosen for, and emailed about, kiosks at `location_id`:
/// enabled, with an explicit Admin or Read only role there. A super user's access to
/// every unit doesn't count; they need a role at this one like anyone else.
pub fn user_qualifies(user: &User, location_id: &str) -> bool {
    user.enabled
        && (user.location_grants.iter().any(|l| l == location_id)
            || user
                .location_read_only_grants
                .iter()
                .any(|l| l == location_id))
}

/// "15 minutes", "1 hour", "24 hours": a threshold as the admin form and emails name it.
pub fn describe_secs(secs: u64) -> String {
    let (n, unit) = if secs.is_multiple_of(HOUR) {
        (secs / HOUR, "hour")
    } else {
        (secs.div_ceil(MINUTE), "minute")
    };
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_info::ClientInfo;
    use crate::db::OfflineAlert;

    fn kiosk(env: Option<&str>, after_secs: Option<u64>) -> Session {
        Session {
            id: "k1".into(),
            name: "Front desk".into(),
            location_id: "loc-a".into(),
            active: true,
            last_contact: Some(1),
            client_version: None,
            client_info: env.map(|env| ClientInfo {
                env: Some(env.into()),
                ..Default::default()
            }),
            client_info_updated_at: None,
            config: Default::default(),
            healthcheck_url: None,
            key_fingerprint: None,
            key_expires_at: None,
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: OfflineAlert {
                enabled: true,
                after_secs,
                user_ids: vec![],
                alerted_last_contact: None,
            },
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn thresholds_follow_the_kiosks_own_report() {
        assert_eq!(thresholds(&kiosk(Some("preprod"), None))[0], 15 * 60);
        assert_eq!(thresholds(&kiosk(Some("prod"), None))[0], 30 * 60);
        // Not reported, or somewhere else: prod's, the safe side.
        assert_eq!(thresholds(&kiosk(None, None))[0], 30 * 60);
        assert_eq!(thresholds(&kiosk(Some("qa"), None))[0], 30 * 60);
    }

    #[test]
    fn a_kiosk_moved_to_prod_is_raised_to_its_minimum() {
        assert_eq!(
            effective_after_secs(&kiosk(Some("preprod"), Some(900))),
            900
        );
        assert_eq!(effective_after_secs(&kiosk(Some("prod"), Some(900))), 1800);
        assert_eq!(
            effective_after_secs(&kiosk(Some("prod"), Some(4 * 3600))),
            4 * 3600
        );
        assert_eq!(effective_after_secs(&kiosk(Some("preprod"), None)), 900);
        assert_eq!(effective_after_secs(&kiosk(None, None)), 1800);
    }

    #[test]
    fn every_threshold_leaves_five_minutes_beyond_the_longest_gap() {
        // prod: 15 min + 10% splay; preprod: 2 min + 10% after a 5 min write throttle.
        assert!(PROD_THRESHOLDS.iter().all(|&t| t >= 990 + 300));
        assert!(PREPROD_THRESHOLDS.iter().all(|&t| t >= 300 + 132 + 300));
    }

    #[test]
    fn only_an_enabled_user_with_a_role_at_the_unit_qualifies() {
        let user = |enabled, admin: &[&str], read_only: &[&str], is_super| User {
            id: "u1".into(),
            email: "a@example.com".into(),
            is_super,
            is_dev: false,
            enabled,
            location_grants: admin.iter().map(|s| s.to_string()).collect(),
            location_read_only_grants: read_only.iter().map(|s| s.to_string()).collect(),
            access_time: None,
            email_config: Default::default(),
            disaggregate_virtual_periods: false,
            created_at: 0,
            updated_at: 0,
        };
        assert!(user_qualifies(&user(true, &["loc-a"], &[], false), "loc-a"));
        assert!(user_qualifies(&user(true, &[], &["loc-a"], false), "loc-a"));
        assert!(!user_qualifies(
            &user(false, &["loc-a"], &[], false),
            "loc-a"
        ));
        assert!(!user_qualifies(
            &user(true, &["loc-b"], &[], false),
            "loc-a"
        ));
        assert!(!user_qualifies(&user(true, &[], &[], true), "loc-a"));
    }

    #[test]
    fn describes_thresholds() {
        assert_eq!(describe_secs(15 * 60), "15 minutes");
        assert_eq!(describe_secs(3600), "1 hour");
        assert_eq!(describe_secs(24 * 3600), "24 hours");
        assert_eq!(describe_secs(60), "1 minute");
    }
}
