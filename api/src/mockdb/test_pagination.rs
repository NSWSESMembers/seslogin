use crate::db;

use super::Handler;

impl db::TestPaginationStore for Handler {
    async fn list_test_pagination(
        &self,
        _page: db::ListTestPaginationPage,
    ) -> db::Result<Vec<db::TestPaginationRow>> {
        Self::unsupported()
    }
}
