use crate::db::{self, Location};

use super::Handler;

impl db::LocationStore for Handler {
    async fn create_location(
        &self,
        _name: &str,
        _nitc_enabled: Option<u64>,
        _ses_api_headquarters_id: Option<&str>,
    ) -> db::Result<Location> {
        Self::unsupported()
    }
    async fn get_locations<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<Location>>> {
        Self::unsupported()
    }
    async fn list_locations(&self, _filter: db::ListLocationsFilter) -> db::Result<Vec<Location>> {
        Self::unsupported()
    }
    async fn update_location(
        &self,
        _id: &str,
        _change: db::LocationUpdateShape<'_>,
    ) -> db::Result<()> {
        Self::unsupported()
    }
}
