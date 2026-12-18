use crate::db::{self, Category};

use super::Handler;

impl db::CategoryStore for Handler {
    async fn list_categories(&self) -> db::Result<Vec<Category>> {
        Self::unsupported()
    }
    async fn get_categories<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<Category>>> {
        Self::unsupported()
    }
    async fn create_category(
        &self,
        _id: Option<&str>,
        _name: &str,
        _is_virtual: bool,
        _nitc_group_id: Option<&str>,
        _nitc_participant_type: Option<&str>,
        _display: &db::CategoryDisplay,
    ) -> db::Result<Category> {
        Self::unsupported()
    }
    #[allow(clippy::too_many_arguments)]
    async fn update_category(
        &self,
        _id: &str,
        _name: &str,
        _active: bool,
        _is_virtual: bool,
        _nitc_group_id: Option<&str>,
        _nitc_participant_type: Option<&str>,
        _display: &db::CategoryDisplay,
    ) -> db::Result<()> {
        Self::unsupported()
    }
}
