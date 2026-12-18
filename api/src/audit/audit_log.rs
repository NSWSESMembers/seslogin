//! [`db::AuditLogStore`] for [`AuditingHandler`]. Nothing here is audited: these are
//! the audit log's own reads and writes.

use crate::db::{self, AuditEntry};

use super::AuditingHandler;

impl<D: db::Handler> db::AuditLogStore for AuditingHandler<D> {
    async fn put_audit_entry(&self, entry: &AuditEntry) -> db::Result<()> {
        self.inner.put_audit_entry(entry).await
    }
    // A read: nothing to audit.
    async fn list_audit_entries(
        &self,
        query: db::ListAuditEntriesQuery,
    ) -> db::Result<Vec<AuditEntry>> {
        self.inner.list_audit_entries(query).await
    }
}
