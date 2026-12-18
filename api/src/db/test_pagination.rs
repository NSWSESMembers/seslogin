//! The pagination test fixture: the `test_pagination` table, read only by
//! `pagination-test-server`. The row type, the page shapes and [`TestPaginationStore`].

use super::Result;

#[derive(Clone, Debug, PartialEq)]
pub struct TestPaginationRow {
    pub id: String,
    pub group_id: i64,
    pub number: i64,
    pub name: String,
    pub odd: Option<i64>,
    pub even: Option<String>,
    pub mod5: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestPaginationFilter {
    OddOnly,
    EvenOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestPaginationCursor {
    pub number: i64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListTestPaginationPage {
    pub after: Option<TestPaginationCursor>,
    pub before: Option<TestPaginationCursor>,
    pub limit: i32,
    /// true → scan descending (highest number first); false → ascending
    pub descending: bool,
    pub filter: Option<TestPaginationFilter>,
}

/// The `test_pagination` table: fixture rows for the pagination test server. One of the domain
/// traits [`super::Handler`] is made of.
pub trait TestPaginationStore: Sync {
    fn list_test_pagination(
        &self,
        page: ListTestPaginationPage,
    ) -> impl Future<Output = Result<Vec<TestPaginationRow>>> + Send;
}
