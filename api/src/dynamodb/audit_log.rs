//! The `audit_log` table: hydration, the items an entry is written as, and
//! [`db::AuditLogStore`].

use std::collections::HashMap;

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Error, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{Handler, HydrationError, Item, hydrate_items_lenient, record_capacity, sdk_err_msg};

/// The `audit_log` items for one event: one per affected location, or a single item with
/// no `location_id` when the entry is global. Exactly one item (the first) carries
/// `scope = "all"`, so the all-locations view lists each event once. The first item keeps
/// the entry's own `id`; the rest get fresh ones. Optional attributes are omitted, never
/// written as Null (see CLAUDE.md).
fn audit_items(entry: &db::AuditEntry) -> db::Result<Vec<HashMap<String, AttributeValue>>> {
    let changes = serde_json::to_string(&entry.changes)
        .map_err(|e| Error::TypeConversion(format!("audit changes serialize: {e}")))?;
    let locations: Vec<Option<&str>> = if entry.location_ids.is_empty() {
        vec![None]
    } else {
        entry
            .location_ids
            .iter()
            .map(|l| Some(l.as_str()))
            .collect()
    };

    Ok(locations
        .into_iter()
        .enumerate()
        .map(|(i, location_id)| {
            let id = if i == 0 { entry.id.clone() } else { new_id() };
            let mut item = HashMap::from([
                (
                    "sk".to_string(),
                    AttributeValue::S(db::audit_sk(entry.ts, &id)),
                ),
                ("id".to_string(), AttributeValue::S(id)),
                ("ts".to_string(), AttributeValue::N(entry.ts.to_string())),
                (
                    "event_id".to_string(),
                    AttributeValue::S(entry.event_id.clone()),
                ),
                (
                    "action".to_string(),
                    AttributeValue::S(entry.action.as_str().to_string()),
                ),
                (
                    "entity_type".to_string(),
                    AttributeValue::S(entry.entity_type.as_str().to_string()),
                ),
                (
                    "entity_id".to_string(),
                    AttributeValue::S(entry.entity_id.clone()),
                ),
                (
                    "actor_kind".to_string(),
                    AttributeValue::S(entry.actor_kind.clone()),
                ),
                ("changes".to_string(), AttributeValue::S(changes.clone())),
            ]);
            if let Some(label) = &entry.entity_label {
                item.insert("entity_label".to_string(), AttributeValue::S(label.clone()));
            }
            if let Some(location_id) = location_id {
                item.insert(
                    "location_id".to_string(),
                    AttributeValue::S(location_id.to_string()),
                );
            }
            if i == 0 {
                item.insert("scope".to_string(), AttributeValue::S("all".to_string()));
            }
            if let Some(actor_id) = &entry.actor_id {
                item.insert("actor_id".to_string(), AttributeValue::S(actor_id.clone()));
            }
            if let Some(via) = &entry.actor_via {
                item.insert("actor_via".to_string(), AttributeValue::S(via.clone()));
            }
            if let Some(ip) = &entry.ip {
                item.insert("ip".to_string(), AttributeValue::S(ip.clone()));
            }
            item
        })
        .collect())
}

/// Hydrate one `audit_log` item. It is a single item of an event, so `location_ids`
/// holds just that item's `location_id` (empty for a global entity).
///
/// Strict about the attributes the UI cannot do without (`ts`, `action`, `entity_type`,
/// `entity_id`, `actor_kind`, `event_id`): a row missing one is reported as a
/// hydration error, which [`audit_entries_from_items`] logs and skips. Lenient about
/// `changes`: it is only detail, so a value that is not the expected JSON shows as an
/// entry with no field changes rather than hiding who did what.
impl TryInto<db::AuditEntry> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<db::AuditEntry, Self::Error> {
        let id = self.id()?;
        let ts = self
            .i64_field("ts")?
            .and_then(|t| u64::try_from(t).ok())
            .ok_or_else(|| anyhow!("AuditEntry missing ts"))?;
        let action = self
            .string_field("action")?
            .ok_or_else(|| anyhow!("AuditEntry missing action"))?;
        let action = db::AuditAction::parse(&action)
            .ok_or_else(|| anyhow!("AuditEntry has unknown action {action:?}"))?;
        let entity_type = self
            .string_field("entity_type")?
            .ok_or_else(|| anyhow!("AuditEntry missing entity_type"))?;
        let entity_type = db::AuditEntityType::parse(&entity_type)
            .ok_or_else(|| anyhow!("AuditEntry has unknown entity_type {entity_type:?}"))?;
        let changes = match self.string_field("changes") {
            Ok(Some(raw)) => serde_json::from_str(&raw).unwrap_or_else(|e| {
                tracing::warn!(audit_id = %id, "unreadable audit changes, showing none: {e}");
                Vec::new()
            }),
            Ok(None) => Vec::new(),
            Err(e) => {
                tracing::warn!(audit_id = %id, "unreadable audit changes, showing none: {e}");
                Vec::new()
            }
        };
        Ok(db::AuditEntry {
            event_id: self
                .string_field("event_id")?
                .ok_or_else(|| anyhow!("AuditEntry missing event_id"))?,
            ts,
            action,
            entity_type,
            entity_id: self
                .string_field("entity_id")?
                .ok_or_else(|| anyhow!("AuditEntry missing entity_id"))?,
            entity_label: self.string_field("entity_label")?,
            location_ids: self.string_field("location_id")?.into_iter().collect(),
            actor_kind: self
                .string_field("actor_kind")?
                .ok_or_else(|| anyhow!("AuditEntry missing actor_kind"))?,
            actor_id: self.string_field("actor_id")?,
            actor_via: self.string_field("actor_via")?,
            ip: self.string_field("ip")?,
            changes,
            id,
        })
    }
}

/// Hydrate a page of `audit_log` items, logging and skipping any that cannot be read so
/// one corrupt row never fails the whole page.
fn audit_entries_from_items(items: Vec<HashMap<String, AttributeValue>>) -> Vec<db::AuditEntry> {
    hydrate_items_lenient::<db::AuditEntry>(Some(items))
        .into_iter()
        .filter_map(|r| match r {
            Ok(entry) => Some(entry),
            Err(e) => {
                tracing::warn!("skipping unreadable audit_log row: {e}");
                None
            }
        })
        .collect()
}

/// How a `list_audit_entries` query maps onto DynamoDB.
#[derive(Debug, PartialEq)]
struct AuditQueryPlan {
    index_name: &'static str,
    /// The GSI's hash key attribute and the value it must equal.
    hash_attr: &'static str,
    hash_value: String,
    scan_forward: bool,
    exclusive_start_key: Option<HashMap<String, AttributeValue>>,
    /// Values for the `entity_type IN (...)` filter, deduplicated. Empty means no filter.
    entity_types: Vec<&'static str>,
}

/// Build the DynamoDB request shape for an audit query. Fails for a malformed cursor —
/// one that is not an [`db::audit_sk`] — rather than sending it to DynamoDB.
///
/// The `ExclusiveStartKey` for a GSI query must carry the base table's key (`id`) as well
/// as the index's two keys. The cursor is the item's `sk`, which embeds the `id` (see
/// [`audit_items`]), so all three can be rebuilt from it plus the scope.
fn audit_query_plan(query: &db::ListAuditEntriesQuery) -> db::Result<AuditQueryPlan> {
    let (index_name, hash_attr, hash_value) = match &query.scope {
        db::AuditScope::Location(location_id) => {
            ("location_id-sk-index", "location_id", location_id.clone())
        }
        db::AuditScope::All => ("scope-sk-index", "scope", "all".to_string()),
    };
    let exclusive_start_key = query
        .page
        .after
        .as_deref()
        .map(|cursor| {
            let id = db::parse_audit_cursor(cursor)
                .ok_or_else(|| Error::TypeConversion(format!("Invalid audit cursor {cursor:?}")))?;
            Ok::<_, Error>(HashMap::from([
                ("id".to_string(), AttributeValue::S(id.to_string())),
                (hash_attr.to_string(), AttributeValue::S(hash_value.clone())),
                ("sk".to_string(), AttributeValue::S(cursor.to_string())),
            ]))
        })
        .transpose()?;
    Ok(AuditQueryPlan {
        index_name,
        hash_attr,
        hash_value,
        // `descending` is the order of the returned page, so it is also the scan order:
        // there is no reversed output to undo.
        scan_forward: !query.page.descending,
        exclusive_start_key,
        entity_types: {
            let mut types: Vec<&'static str> = Vec::new();
            for t in &query.entity_types {
                if !types.contains(&t.as_str()) {
                    types.push(t.as_str());
                }
            }
            types
        },
    })
}

impl db::AuditLogStore for Handler {
    async fn put_audit_entry(&self, entry: &db::AuditEntry) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        for item in audit_items(entry)? {
            let resp = self
                .client
                .put_item()
                .table_name(self.table_name("audit_log"))
                .set_item(Some(item))
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity("put_audit_entry", resp.consumed_capacity(), CapKind::Write);
        }
        Ok(())
    }
    async fn list_audit_entries(
        &self,
        query: db::ListAuditEntriesQuery,
    ) -> db::Result<Vec<db::AuditEntry>> {
        let plan = audit_query_plan(&query)?;
        let fetch_limit = usize::try_from(query.page.limit).unwrap_or(0);
        if fetch_limit == 0 {
            return Ok(Vec::new());
        }
        // `Limit` bounds the items *read*, before the entity_type filter drops any, so a
        // filtered page can come back short while more rows remain. Read in bigger
        // chunks when filtering so a rare type needs fewer round trips.
        let read_limit = if !plan.entity_types.is_empty() {
            fetch_limit.max(100)
        } else {
            fetch_limit
        };
        let read_limit = i32::try_from(read_limit).unwrap_or(i32::MAX);

        let mut exclusive_start_key = plan.exclusive_start_key;
        let mut entries: Vec<db::AuditEntry> = Vec::new();
        loop {
            let mut builder = self
                .client
                .query()
                .table_name(self.table_name("audit_log"))
                .index_name(plan.index_name)
                .key_condition_expression("#h = :h")
                .expression_attribute_names("#h", plan.hash_attr)
                .expression_attribute_values(":h", AttributeValue::S(plan.hash_value.clone()))
                .limit(read_limit)
                .scan_index_forward(plan.scan_forward)
                .return_consumed_capacity(ReturnConsumedCapacity::Total);
            if !plan.entity_types.is_empty() {
                let placeholders: Vec<String> = (0..plan.entity_types.len())
                    .map(|i| format!(":et{i}"))
                    .collect();
                builder = builder
                    .filter_expression(format!("entity_type IN ({})", placeholders.join(", ")));
                for (placeholder, entity_type) in placeholders.into_iter().zip(&plan.entity_types) {
                    builder = builder.expression_attribute_values(
                        placeholder,
                        AttributeValue::S(entity_type.to_string()),
                    );
                }
            }
            if let Some(esk) = exclusive_start_key.take() {
                builder = builder.set_exclusive_start_key(Some(esk));
            }

            let resp = builder
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "list_audit_entries",
                resp.consumed_capacity(),
                CapKind::Read,
            );
            entries.extend(audit_entries_from_items(resp.items.unwrap_or_default()));
            exclusive_start_key = resp.last_evaluated_key;

            if entries.len() >= fetch_limit || exclusive_start_key.is_none() {
                break;
            }
        }
        entries.truncate(fetch_limit);
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use aws_sdk_dynamodb::types::AttributeValue;

    use crate::db;

    use super::{AuditQueryPlan, audit_entries_from_items, audit_items, audit_query_plan};

    fn audit_entry(location_ids: &[&str]) -> db::AuditEntry {
        db::AuditEntry {
            id: "item-1".to_string(),
            event_id: "event-1".to_string(),
            ts: 1_700_000_000,
            action: db::AuditAction::Update,
            entity_type: db::AuditEntityType::Person,
            entity_id: "p1".to_string(),
            entity_label: None,
            location_ids: location_ids.iter().map(|s| s.to_string()).collect(),
            actor_kind: "system".to_string(),
            actor_id: None,
            actor_via: None,
            ip: None,
            changes: vec![db::AuditFieldChange {
                field: "location_id".to_string(),
                before: Some(serde_json::json!("a")),
                after: Some(serde_json::json!("b")),
            }],
        }
    }

    /// A global entry is a single item with no `location_id`, and omits every absent
    /// optional attribute rather than writing Null.
    #[test]
    fn a_global_audit_entry_is_one_item_without_location_or_nulls() {
        let items = audit_items(&audit_entry(&[])).unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert!(!item.contains_key("location_id"));
        assert_eq!(item["scope"], AttributeValue::S("all".to_string()));
        assert_eq!(
            item["sk"],
            AttributeValue::S("1700000000#item-1".to_string())
        );
        for absent in ["entity_label", "actor_id", "actor_via", "ip"] {
            assert!(!item.contains_key(absent), "{absent} should be omitted");
        }
        assert!(item.values().all(|v| !matches!(v, AttributeValue::Null(_))));
    }

    /// One item per location, sharing `event_id`, with `scope = "all"` on exactly one.
    #[test]
    fn a_multi_location_audit_entry_writes_one_item_per_location_with_one_scope() {
        let items = audit_items(&audit_entry(&["a", "b"])).unwrap();
        assert_eq!(items.len(), 2);
        let locations: Vec<_> = items
            .iter()
            .map(|i| i["location_id"].as_s().unwrap().as_str())
            .collect();
        assert_eq!(locations, vec!["a", "b"]);
        assert_eq!(items.iter().filter(|i| i.contains_key("scope")).count(), 1);
        assert!(items[0].contains_key("scope"));
        for item in &items {
            assert_eq!(item["event_id"], AttributeValue::S("event-1".to_string()));
            let id = item["id"].as_s().unwrap();
            assert_eq!(item["sk"].as_s().unwrap(), &format!("1700000000#{id}"));
        }
        assert_ne!(items[0]["id"], items[1]["id"]);
    }

    #[test]
    fn audit_changes_are_stored_as_a_json_string_omitting_absent_sides() {
        let item = &audit_items(&audit_entry(&[])).unwrap()[0];
        let changes: serde_json::Value =
            serde_json::from_str(item["changes"].as_s().unwrap()).unwrap();
        assert_eq!(
            changes,
            serde_json::json!([{ "field": "location_id", "before": "a", "after": "b" }])
        );
    }

    /// What a reader gets back for each item an entry was written as: the same entry, with
    /// the item's own id and its one location.
    #[test]
    fn audit_items_hydrate_back_into_entries() {
        let entry = db::AuditEntry {
            entity_label: Some("Alice Anderson".to_string()),
            actor_id: Some("u1".to_string()),
            actor_via: Some("oauth_grant:g1".to_string()),
            ip: Some("203.0.113.7".to_string()),
            ..audit_entry(&["a", "b"])
        };
        let items = audit_items(&entry).unwrap();
        let read = audit_entries_from_items(items.clone());
        assert_eq!(read.len(), 2);
        assert_eq!(
            read[0],
            db::AuditEntry {
                location_ids: vec!["a".to_string()],
                ..entry.clone()
            }
        );
        assert_eq!(read[1].location_ids, vec!["b".to_string()]);
        assert_eq!(read[1].id, items[1]["id"].as_s().unwrap().as_str());
        // The cursor a reader hands back is the item's stored sk.
        for (entry, item) in read.iter().zip(&items) {
            assert_eq!(&entry.sk(), item["sk"].as_s().unwrap());
        }
        // A global entry hydrates with no location.
        let global = audit_entries_from_items(audit_items(&audit_entry(&[])).unwrap());
        assert!(global[0].location_ids.is_empty());
    }

    #[test]
    fn a_malformed_audit_row_is_skipped_without_failing_the_page() {
        let good = audit_items(&audit_entry(&["a"])).unwrap().remove(0);
        let mut without_ts = good.clone();
        without_ts.remove("ts");
        let mut unknown_action = good.clone();
        unknown_action.insert(
            "action".to_string(),
            AttributeValue::S("explode".to_string()),
        );
        let mut unknown_entity = good.clone();
        unknown_entity.insert(
            "entity_type".to_string(),
            AttributeValue::S("widget".to_string()),
        );
        let mut wrong_type = good.clone();
        wrong_type.insert("ts".to_string(), AttributeValue::S("soon".to_string()));

        let read = audit_entries_from_items(vec![
            without_ts,
            good.clone(),
            unknown_action,
            unknown_entity,
            wrong_type,
        ]);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].id, "item-1");
    }

    /// `changes` is detail: a row whose changes are unreadable still shows who did what.
    #[test]
    fn unreadable_audit_changes_hydrate_as_no_changes() {
        for bad in [
            AttributeValue::S("not json".to_string()),
            AttributeValue::S(r#"{"field":"x"}"#.to_string()),
            AttributeValue::N("5".to_string()),
        ] {
            let mut item = audit_items(&audit_entry(&["a"])).unwrap().remove(0);
            item.insert("changes".to_string(), bad);
            let read = audit_entries_from_items(vec![item]);
            assert_eq!(read.len(), 1);
            assert!(read[0].changes.is_empty());
        }
        let mut item = audit_items(&audit_entry(&["a"])).unwrap().remove(0);
        item.remove("changes");
        assert!(audit_entries_from_items(vec![item])[0].changes.is_empty());
    }

    fn audit_query(
        scope: db::AuditScope,
        after: Option<&str>,
        descending: bool,
    ) -> db::ListAuditEntriesQuery {
        db::ListAuditEntriesQuery {
            scope,
            entity_types: Vec::new(),
            page: db::ListAuditEntriesPage {
                after: after.map(String::from),
                limit: 11,
                descending,
            },
        }
    }

    #[test]
    fn a_location_audit_query_uses_the_location_index_and_rebuilds_the_start_key() {
        let plan = audit_query_plan(&audit_query(
            db::AuditScope::Location("loc-a".to_string()),
            Some("1700000000#Ab3-_x"),
            true,
        ))
        .unwrap();
        assert_eq!(
            plan,
            AuditQueryPlan {
                index_name: "location_id-sk-index",
                hash_attr: "location_id",
                hash_value: "loc-a".to_string(),
                // Newest first is a backwards scan of the ascending sort key.
                scan_forward: false,
                // Base table key plus both index keys, all rebuilt from the cursor.
                exclusive_start_key: Some(HashMap::from([
                    ("id".to_string(), AttributeValue::S("Ab3-_x".to_string())),
                    (
                        "location_id".to_string(),
                        AttributeValue::S("loc-a".to_string())
                    ),
                    (
                        "sk".to_string(),
                        AttributeValue::S("1700000000#Ab3-_x".to_string())
                    ),
                ])),
                entity_types: Vec::new(),
            }
        );
    }

    #[test]
    fn an_all_scope_audit_query_uses_the_scope_index() {
        let mut query = audit_query(db::AuditScope::All, Some("0000000005#zz"), false);
        query.entity_types = vec![
            db::AuditEntityType::Person,
            db::AuditEntityType::Period,
            db::AuditEntityType::Person,
        ];
        let plan = audit_query_plan(&query).unwrap();
        assert_eq!(plan.index_name, "scope-sk-index");
        assert_eq!(plan.hash_attr, "scope");
        assert_eq!(plan.hash_value, "all");
        assert!(plan.scan_forward);
        // Duplicates are dropped rather than sent as repeated `IN` values.
        assert_eq!(plan.entity_types, vec!["person", "period"]);
        let esk = plan.exclusive_start_key.unwrap();
        assert_eq!(esk["scope"], AttributeValue::S("all".to_string()));
        assert_eq!(esk["id"], AttributeValue::S("zz".to_string()));
        assert!(!esk.contains_key("location_id"));
    }

    #[test]
    fn an_audit_query_without_a_cursor_has_no_start_key() {
        let plan = audit_query_plan(&audit_query(db::AuditScope::All, None, true)).unwrap();
        assert_eq!(plan.exclusive_start_key, None);
    }

    #[test]
    fn a_malformed_audit_cursor_is_an_error_not_a_request() {
        for bad in [
            "", "garbage", "123#", "#abc", "12x4#abc", "123#a b", "123#a#b",
        ] {
            assert!(
                audit_query_plan(&audit_query(db::AuditScope::All, Some(bad), true)).is_err(),
                "{bad:?} was accepted"
            );
        }
    }
}
