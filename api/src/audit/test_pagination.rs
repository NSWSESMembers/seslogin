//! [`db::TestPaginationStore`] for [`AuditingHandler`]. Read only, so nothing to audit.

use crate::db;

use super::AuditingHandler;

impl<D: db::Handler> db::TestPaginationStore for AuditingHandler<D> {
    async fn list_test_pagination(
        &self,
        page: db::ListTestPaginationPage,
    ) -> db::Result<Vec<db::TestPaginationRow>> {
        self.inner.list_test_pagination(page).await
    }
}
