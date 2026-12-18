//! Crediting a sign-in or sign-out to the member's badges and their units' trophies.

use anyhow::Result;
use async_graphql::{Enum, ID, SimpleObject};
use tracing::warn;

use crate::app::{App, HasDb};
use crate::db::{self, CategoryStore, LocationStore, PersonStore, SessionStore};
use crate::{badge_store, badges, trophies, trophy_scan};

/// Whether a kiosk's config opts it into badges (`"gamification": true`). The admin
/// form only offers the option at a location with gamification on, but the location
/// is checked separately on every scan, so a kiosk left switched on at a location
/// that later opts out does nothing.
fn session_gamification_enabled(config: &serde_json::Map<String, serde_json::Value>) -> bool {
    config
        .get("gamification")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Whether a member took a unit trophy or lost one.
#[derive(Enum, Copy, Clone, Eq, PartialEq)]
enum TrophyChangeKind {
    Taken,
    Lost,
}

/// A change to one of a unit's perpetual trophies, for the kiosk to show the member.
#[derive(SimpleObject)]
pub(super) struct TrophyChange {
    /// The trophy's ID, e.g. `kettle`.
    trophy_id: ID,
    /// e.g. `The Kettle`.
    name: String,
    kind: TrophyChangeKind,
    /// The winning score or claim, e.g. `9 busy days` or `212 days away`.
    value_label: String,
    /// Who they took it from, or who took it from them, by name; null if nobody held it.
    other_person_name: Option<String>,
    /// The unit the trophy belongs to.
    location_name: String,
}

#[derive(SimpleObject)]
pub(super) struct BadgeAward {
    id: String,
    name: String,
    description: String,
    tier: String,
    icon: String,
}

pub(super) async fn location_by_id<A: App + HasDb + Send + Sync>(
    app: &A,
    id: &str,
) -> Result<Option<db::Location>> {
    Ok(app
        .db()
        .get_locations(&[id])
        .await?
        .into_iter()
        .next()
        .flatten())
}

/// The member a kiosk scan should credit with badges, or `None` when the scan
/// doesn't count: badges are only worked out when the kiosk's location, the kiosk
/// itself (its `gamification` config key) and at least one of the member's units (primary
/// or secondary) all have gamification switched on. Checked cheapest-first, so a kiosk at a location that
/// is not taking part costs one location read and nothing else.
pub(super) async fn kiosk_badge_member<A: App + HasDb + Send + Sync>(
    app: &A,
    session_id: &str,
    location: &db::Location,
    person_id: &str,
) -> Result<Option<db::Person>> {
    if !location.gamification_enabled {
        return Ok(None);
    }
    let session = app
        .db()
        .get_sessions(&[session_id])
        .await?
        .into_iter()
        .next()
        .flatten();
    if !session.is_some_and(|s| session_gamification_enabled(&s.config)) {
        return Ok(None);
    }
    let Some(person) = app
        .db()
        .get_persons(&[person_id])
        .await?
        .into_iter()
        .next()
        .flatten()
    else {
        return Ok(None);
    };
    if !member_gamification_enabled(app, &person, location).await? {
        return Ok(None);
    }
    Ok(Some(person))
}

/// Whether badge work applies to `person` at `location`: gamification is on at any of
/// the member's units (primary or secondary), or `location` itself is one of them. A
/// visitor from a unit that is not taking part is not counted.
pub(super) async fn member_gamification_enabled<A: App + HasDb + Send + Sync>(
    app: &A,
    person: &db::Person,
    location: &db::Location,
) -> Result<bool> {
    if person.is_member_of(&location.id) {
        // At one of their own units; `location.gamification_enabled` is checked by
        // the caller, and that unit being on is enough.
        return Ok(location.gamification_enabled);
    }
    let ids = person.member_location_ids();
    let locations = app.db().get_locations(&ids).await?;
    Ok(locations
        .into_iter()
        .flatten()
        .any(|unit| unit.gamification_enabled))
}

/// The visiting member a sign-in at `location` should credit with the passport stamps
/// and distance badges alone (`apply_passport_check_in`), or `None`: only when `location` is not
/// taking part in badges, is none of the member's units, and at least one of their
/// units is taking part. A unit that is not taking part still counts towards a
/// visitor's passport and distance badges, though it shows no badges itself.
pub(super) async fn passport_badge_member<A: App + HasDb + Send + Sync>(
    app: &A,
    location: &db::Location,
    person_id: &str,
) -> Result<Option<db::Person>> {
    if location.gamification_enabled {
        return Ok(None);
    }
    let Some(person) = app
        .db()
        .get_persons(&[person_id])
        .await?
        .into_iter()
        .next()
        .flatten()
    else {
        return Ok(None);
    };
    Ok(passport_applies(app, &person, location)
        .await?
        .then_some(person))
}

/// `passport_badge_member` for a member already read.
pub(super) async fn passport_applies<A: App + HasDb + Send + Sync>(
    app: &A,
    person: &db::Person,
    location: &db::Location,
) -> Result<bool> {
    Ok(!location.gamification_enabled
        && !person.is_member_of(&location.id)
        && member_gamification_enabled(app, person, location).await?)
}

/// Record a visitor's sign-in at a unit not taking part (see `passport_badge_member`):
/// the passport stamps, and the distance badges when both ends have coordinates.
/// Anything earned is left undisplayed, to be celebrated at the member's next scan at
/// a kiosk that shows badges.
pub(super) async fn apply_passport_check_in<A: App + HasDb + Send + Sync>(
    app: &A,
    person: &db::Person,
    location: &db::Location,
    at: u64,
) -> Result<()> {
    let away_distance_km = away_distance_km(app, person, location).await?;
    badge_store::update(app.db(), person, |_, state| {
        let _ = badges::apply_passport_check_in(state, &location.id, at);
        if let Some(km) = away_distance_km {
            let _ = badges::apply_away_distance(state, &location.id, km, at);
        }
        Some(())
    })
    .await?;
    Ok(())
}

/// How far `location` is from the nearest of the member's units that has
/// coordinates, for the distance badges, or `None` when `location` or all of those
/// units have none.
pub(super) async fn away_distance_km<A: App + HasDb + Send + Sync>(
    app: &A,
    person: &db::Person,
    location: &db::Location,
) -> Result<Option<f64>> {
    let coordinates = |location: &db::Location| {
        let details = &location.ses_details;
        details.latitude.zip(details.longitude)
    };
    let Some(here) = coordinates(location) else {
        return Ok(None);
    };
    let ids = person.member_location_ids();
    let units = app.db().get_locations(&ids).await?;
    Ok(units
        .iter()
        .flatten()
        .filter_map(coordinates)
        .map(|unit| badges::distance_km(unit, here))
        .min_by(f64::total_cmp))
}

pub(super) async fn category_is_virtual<A: App + HasDb + Send + Sync>(
    app: &A,
    category_id: &str,
) -> Result<bool> {
    Ok(app
        .db()
        .get_categories(&[category_id])
        .await?
        .into_iter()
        .next()
        .flatten()
        .is_some_and(|category| category.is_virtual))
}

/// Credit a kiosk sign-in or sign-out to the member's badges, returning the awards
/// to celebrate. Best-effort: the scan itself has already been written, so a
/// failure here is logged and treated as "nothing earned" rather than failing a
/// sign-in or sign-out that did happen.
///
/// `display` is false when the caller has no way to show the awards (an older
/// kiosk, or `scanSignOut`): they are still earned, but stay undisplayed so they
/// are celebrated on the member's next scan at a kiosk that can show them.
#[allow(clippy::too_many_arguments)]
pub(super) async fn award_kiosk_badges<A: App + HasDb + Send + Sync>(
    app: &A,
    session_id: &str,
    location_id: &str,
    person_id: &str,
    event: badges::BadgeEvent,
    sign_out_category_id: Option<&str>,
    sign_out_times: Option<(u64, u64)>,
    display: bool,
) -> Vec<BadgeAward> {
    let result = async {
        let Some(location) = location_by_id(app, location_id).await? else {
            return Ok(vec![]);
        };
        let Some(person) = kiosk_badge_member(app, session_id, &location, person_id).await? else {
            if matches!(event, badges::BadgeEvent::CheckIn)
                && let Some(person) = passport_badge_member(app, &location, person_id).await?
            {
                // This kiosk doesn't celebrate badges, so any stamp waits for one
                // that does.
                apply_passport_check_in(app, &person, &location, crate::clock::now_sec()).await?;
            }
            return Ok(vec![]);
        };
        // Kiosks don't list virtual categories, but a quick-pick can still offer one
        // that was recently used at the location.
        let event = match (event, sign_out_category_id) {
            (badges::BadgeEvent::SignOut, Some(category_id))
                if category_is_virtual(app, category_id).await? =>
            {
                badges::BadgeEvent::VirtualSignOut
            }
            (event, _) => event,
        };
        apply_badge_event(
            app,
            &person,
            &location,
            event,
            sign_out_category_id,
            sign_out_times,
            display,
        )
        .await
    }
    .await;
    result.unwrap_or_else(|e: anyhow::Error| {
        warn!("failed to work out badges for person {person_id}: {e:?}");
        vec![]
    })
}

/// The perpetual trophy work for a kiosk scan: on a sign-in (`signed_in` is the new
/// period) the member may take The Boomerang at a unit of theirs, or The Odometer at
/// each of their units with gamification on when they sign in at a unit that is none
/// of theirs. When `show` is set, the trophy changes they haven't seen yet at their
/// own units are returned too, and cleared. Under the same conditions as badges
/// (`kiosk_badge_member`); best-effort like them, so a failure is logged and
/// treated as nothing to show. The nightly run settles anything a scan misses.
pub(super) async fn kiosk_trophy_changes<A: App + HasDb + Send + Sync>(
    app: &A,
    session_id: &str,
    location_id: &str,
    person_id: &str,
    signed_in: Option<&db::Period>,
    show: bool,
) -> Vec<TrophyChange> {
    let result = async {
        let Some(location) = location_by_id(app, location_id).await? else {
            return Ok(vec![]);
        };
        let Some(person) = kiosk_badge_member(app, session_id, &location, person_id).await? else {
            return Ok(vec![]);
        };
        let db = app.db();
        let now = crate::clock::now_sec();
        let mut changes = Vec::new();
        if let Some(period) = signed_in {
            if person.is_member_of(location_id) {
                let virtual_ids: std::collections::HashSet<String> = db
                    .list_categories()
                    .await?
                    .into_iter()
                    .filter(|c| c.is_virtual)
                    .map(|c| c.id)
                    .collect();
                if let Some(claim) = trophy_scan::boomerang_claim(db, period, &virtual_ids).await? {
                    changes.extend(
                        trophy_scan::try_claim(db, location_id, "boomerang", &claim, now).await?,
                    );
                }
            } else if let Some(km) = away_distance_km(app, &person, &location).await?
                && let Some(claim) = trophy_scan::odometer_claim(period, km)
            {
                let units = db.get_locations(&person.member_location_ids()).await?;
                for unit in units
                    .into_iter()
                    .flatten()
                    .filter(|u| u.gamification_enabled)
                {
                    changes.extend(
                        trophy_scan::try_claim(db, &unit.id, "odometer", &claim, now).await?,
                    );
                }
            }
        }
        if show {
            changes.extend(
                trophy_scan::take_notices(db, person_id, &person.member_location_ids()).await?,
            );
        }
        describe_trophy_changes(app, changes).await
    }
    .await;
    result.unwrap_or_else(|e: anyhow::Error| {
        warn!("failed to work out trophies for person {person_id}: {e:?}");
        vec![]
    })
}

/// Put names to trophy changes for the kiosk.
pub(super) async fn describe_trophy_changes<A: App + HasDb + Send + Sync>(
    app: &A,
    changes: Vec<trophy_scan::ScanTrophyChange>,
) -> Result<Vec<TrophyChange>> {
    if changes.is_empty() {
        return Ok(vec![]);
    }
    let db = app.db();
    let person_ids: Vec<&str> = changes
        .iter()
        .filter_map(|c| c.other_person_id.as_deref())
        .collect();
    let people: std::collections::HashMap<String, String> = db
        .get_persons(&person_ids)
        .await?
        .into_iter()
        .flatten()
        .map(|p| (p.id.clone(), format!("{} {}", p.first_name, p.last_name)))
        .collect();
    let location_ids: Vec<&str> = changes.iter().map(|c| c.location_id.as_str()).collect();
    let locations: std::collections::HashMap<String, String> = db
        .get_locations(&location_ids)
        .await?
        .into_iter()
        .flatten()
        .map(|l| (l.id, l.name))
        .collect();
    Ok(changes
        .into_iter()
        .filter_map(|c| {
            let trophy = trophies::definition(&c.trophy_id)?;
            Some(TrophyChange {
                trophy_id: ID(c.trophy_id),
                name: trophy.name.to_string(),
                kind: match c.kind {
                    db::TrophyNoticeKind::Taken => TrophyChangeKind::Taken,
                    db::TrophyNoticeKind::Lost => TrophyChangeKind::Lost,
                },
                value_label: trophies::value_label(trophy.unit, c.value),
                other_person_name: c.other_person_id.and_then(|id| people.get(&id).cloned()),
                location_name: locations.get(&c.location_id).cloned().unwrap_or_default(),
            })
        })
        .collect())
}

/// Apply both halves of a directly-created (non-kiosk) period to badge progress:
/// a check-in at `start_time` followed by a sign-out at `end_time`. Kept as two
/// separate `apply_event` calls (rather than a bespoke "period" event) so the same
/// counters, streaks and easter eggs that kiosk check-in/sign-out feed into stay in
/// step for API-created periods too.
///
/// Only when both the period's location and at least one of the member's units (primary
/// or secondary) have gamification on; a location that is not taking part does no badge work at all,
/// and is backfilled when it is switched on. Any award earned this way stays
/// undisplayed until the member's next scan at a kiosk that celebrates badges, as
/// there is no kiosk screen here. Best-effort, like `award_kiosk_badges`: the period
/// has already been created.
///
/// A period in a virtual category has no sign-in half and counts only towards its
/// own category's badges (see `BadgeEvent::VirtualSignOut`).
pub(super) async fn apply_badge_events_for_period<A: App + HasDb + Send + Sync>(
    app: &A,
    person: &db::Person,
    location: &db::Location,
    start_time: u64,
    end_time: u64,
    category: &db::Category,
) {
    let result = async {
        if !location.gamification_enabled {
            if !category.is_virtual && passport_applies(app, person, location).await? {
                apply_passport_check_in(app, person, location, start_time).await?;
            }
            return Ok(());
        }
        if !member_gamification_enabled(app, person, location).await? {
            return Ok(());
        }

        let visiting = !person.is_member_of(&location.id);
        let away_distance_km = if visiting && !category.is_virtual {
            away_distance_km(app, person, location).await?
        } else {
            None
        };
        badge_store::update(app.db(), person, |_, state| {
            let sign_out = if category.is_virtual {
                badges::BadgeEvent::VirtualSignOut
            } else {
                let _ = badges::apply_event(
                    state,
                    &location.id,
                    badges::BadgeEvent::CheckIn,
                    start_time,
                    visiting,
                    None,
                    None,
                );
                if let Some(km) = away_distance_km {
                    let _ = badges::apply_away_distance(state, &location.id, km, start_time);
                }
                badges::BadgeEvent::SignOut
            };
            let _ = badges::apply_event(
                state,
                &location.id,
                sign_out,
                end_time,
                visiting,
                Some(&category.id),
                Some((start_time, end_time)),
            );
            Some(())
        })
        .await?;
        Ok(())
    }
    .await;
    if let Err(e) = result {
        let e: anyhow::Error = e;
        warn!("failed to work out badges for person {}: {e:?}", person.id);
    }
}

/// Apply one kiosk event to a member's badge state and save it. With `display`, also
/// returns every award not yet celebrated — including ones earned silently, by the
/// nightly evaluator or a directly-created period — and marks them celebrated.
pub(super) async fn apply_badge_event<A: App + HasDb + Send + Sync>(
    app: &A,
    person: &db::Person,
    location: &db::Location,
    event: badges::BadgeEvent,
    sign_out_category_id: Option<&str>,
    sign_out_times: Option<(u64, u64)>,
    display: bool,
) -> Result<Vec<BadgeAward>> {
    let now = crate::clock::now_sec();
    let visiting = !person.is_member_of(&location.id);
    let away_distance_km = if visiting && matches!(event, badges::BadgeEvent::CheckIn) {
        away_distance_km(app, person, location).await?
    } else {
        None
    };
    // `None` when the member's badge state is unreadable: nothing was saved, so there
    // is nothing to celebrate.
    let awards_to_display = badge_store::update(app.db(), person, |_, state| {
        let _ = badges::apply_event(
            state,
            &location.id,
            event.clone(),
            now,
            visiting,
            sign_out_category_id,
            sign_out_times,
        );
        if let Some(km) = away_distance_km {
            let _ = badges::apply_away_distance(state, &location.id, km, now);
        }
        if !display {
            return Some(vec![]);
        }
        let undisplayed = badges::undisplayed_awards_all_locations(state);
        let badge_ids: Vec<String> = undisplayed
            .iter()
            .map(|award| award.badge.id.clone())
            .collect();
        badges::mark_awards_displayed_all_locations(state, &badge_ids);
        Some(undisplayed)
    })
    .await?
    .unwrap_or_default();

    // A "passport" (first-signin-at-location) badge's display name is the name of the
    // location it was earned at, which — now that awards can surface at a later,
    // different location — is not necessarily `location` (the current scan location).
    // Resolve each such badge's actual location by ID rather than assuming it's here.
    let award_location_ids: Vec<&str> = awards_to_display
        .iter()
        .filter_map(|award| badges::first_signin_badge_location_id(&award.badge.id))
        .collect();
    let award_location_name_by_id: std::collections::HashMap<String, String> =
        if award_location_ids.is_empty() {
            std::collections::HashMap::new()
        } else {
            app.db()
                .get_locations(&award_location_ids)
                .await?
                .into_iter()
                .flatten()
                .map(|loc| (loc.id, loc.name))
                .collect()
        };

    Ok(awards_to_display
        .into_iter()
        .map(|award| {
            let badge_id = award.badge.id.clone();
            let (name, description) = if let Some(badge_location_id) =
                badges::first_signin_badge_location_id(&badge_id)
            {
                match award_location_name_by_id.get(badge_location_id) {
                    Some(badge_location_name) => (
                        badge_location_name.clone(),
                        format!("Visited {}", badge_location_name),
                    ),
                    None => (award.badge.name, award.badge.description),
                }
            } else {
                (award.badge.name, award.badge.description)
            };

            BadgeAward {
                id: badge_id,
                name,
                description,
                tier: award.badge.tier,
                icon: award.badge.icon,
            }
        })
        .collect())
}
