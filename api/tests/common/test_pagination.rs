//! [`FakeDb`]'s pagination test fixture: unsupported, since no test reads it.

use seslogin::db;

use super::{FakeDb, unsupported};

impl db::TestPaginationStore for FakeDb {
    async fn list_test_pagination(
        &self,
        _page: db::ListTestPaginationPage,
    ) -> db::Result<Vec<db::TestPaginationRow>> {
        unsupported()
    }
}
