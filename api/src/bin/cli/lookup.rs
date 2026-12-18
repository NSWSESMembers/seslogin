//! Reading records by ID, and decoding referenced IDs to names.

use anyhow::{Result, anyhow};
use seslogin::db::Handler;
use std::collections::HashMap;

pub(super) async fn location_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let unique: Vec<&String> = {
        let mut v: Vec<&String> = ids.iter().collect();
        v.sort();
        v.dedup();
        v
    };
    if unique.is_empty() {
        return map;
    }
    let refs: Vec<&str> = unique.iter().map(|s| s.as_str()).collect();
    if let Ok(locs) = db.get_locations(&refs).await {
        for loc in locs.into_iter().flatten() {
            map.insert(loc.id.clone(), loc.name.clone());
        }
    }
    map
}

/// Dedup IDs (DynamoDB BatchGetItem rejects duplicate keys) and return them as `&str`.
pub(super) fn unique_refs(ids: &[String]) -> Vec<&str> {
    let mut v: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

pub(super) async fn person_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(persons) = db.get_persons(&refs).await {
        for p in persons.into_iter().flatten() {
            map.insert(p.id.clone(), format!("{} {}", p.first_name, p.last_name));
        }
    }
    map
}

pub(super) async fn category_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(cats) = db.get_categories(&refs).await {
        for c in cats.into_iter().flatten() {
            map.insert(c.id.clone(), c.name.clone());
        }
    }
    map
}

pub(super) async fn session_names(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(sessions) = db.get_sessions(&refs).await {
        for s in sessions.into_iter().flatten() {
            map.insert(s.id.clone(), s.name.clone());
        }
    }
    map
}

pub(super) async fn user_emails(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(users) = db.get_users(&refs).await {
        for u in users.into_iter().flatten() {
            map.insert(u.id.clone(), u.email.clone());
        }
    }
    map
}

/// Map NITC event IDs to their event date (the natural human identifier for an event).
pub(super) async fn nitc_event_dates(db: &impl Handler, ids: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let refs = unique_refs(ids);
    if refs.is_empty() {
        return map;
    }
    if let Ok(events) = db.get_nitc_events_by_ids(&refs).await {
        for e in events.into_iter().flatten() {
            map.insert(e.id.clone(), e.event_date.to_string());
        }
    }
    map
}

/// Fetch records by ID, warning (to stderr) about any IDs that weren't found.
pub(super) async fn fetch_present<T, F, Fut>(ids: &[String], f: F) -> Result<Vec<T>>
where
    F: Fn(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Option<T>>>>,
{
    if ids.is_empty() {
        return Err(anyhow!("expected at least one id"));
    }
    // Dedup for the batch call (BatchGetItem rejects duplicate keys).
    let deduped: Vec<String> = unique_refs(ids)
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    let results = f(deduped.clone()).await?;
    let mut out = Vec::new();
    for (id, r) in deduped.iter().zip(results) {
        match r {
            Some(v) => out.push(v),
            None => eprintln!("not found: {}", id),
        }
    }
    Ok(out)
}
