//! [`FakeDb`]'s audit log.

use std::sync::atomic::Ordering;

use seslogin::db;

use super::FakeDb;

impl db::AuditLogStore for FakeDb {
    async fn put_audit_entry(&self, entry: &db::AuditEntry) -> db::Result<()> {
        if self.fail_audit_writes.load(Ordering::SeqCst) {
            return Err(db::Error::Infrastructure(
                "audit_log table does not exist".to_string(),
            ));
        }
        self.audit_log.lock().unwrap().push(entry.clone());
        Ok(())
    }
    async fn list_audit_entries(
        &self,
        query: db::ListAuditEntriesQuery,
    ) -> db::Result<Vec<db::AuditEntry>> {
        // Fan an entry out into table items the way `dynamodb::audit_items` does: one per
        // location (or a single location-less one), the first carrying `scope = "all"`
        // and the entry's own id, the rest with derived ids.
        let mut items: Vec<db::AuditEntry> = Vec::new();
        for entry in self.audit_log.lock().unwrap().iter() {
            let locations: Vec<Option<&String>> = if entry.location_ids.is_empty() {
                vec![None]
            } else {
                entry.location_ids.iter().map(Some).collect()
            };
            for (i, location) in locations.into_iter().enumerate() {
                let in_scope = match &query.scope {
                    db::AuditScope::All => i == 0,
                    db::AuditScope::Location(wanted) => location == Some(wanted),
                };
                if !in_scope {
                    continue;
                }
                let mut item = entry.clone();
                if i > 0 {
                    item.id = format!("{}-{i}", entry.id);
                }
                item.location_ids = location.cloned().into_iter().collect();
                items.push(item);
            }
        }
        items.retain(|e| {
            query.entity_types.is_empty() || query.entity_types.contains(&e.entity_type)
        });
        items.sort_by_key(|e| e.sk());
        if query.page.descending {
            items.reverse();
        }
        if let Some(cursor) = &query.page.after {
            db::parse_audit_cursor(cursor)
                .ok_or_else(|| db::Error::TypeConversion(format!("bad cursor {cursor}")))?;
            items.retain(|e| {
                if query.page.descending {
                    e.sk() < *cursor
                } else {
                    e.sk() > *cursor
                }
            });
        }
        items.truncate(usize::try_from(query.page.limit).unwrap_or(0));
        Ok(items)
    }
}
