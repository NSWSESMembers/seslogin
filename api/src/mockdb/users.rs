use crate::db::{self, User};

use super::Handler;

impl db::UserStore for Handler {
    async fn get_users<T: AsRef<str> + Sync>(&self, _ids: &[T]) -> db::Result<Vec<Option<User>>> {
        Self::unsupported()
    }
    async fn get_user_id_by_email(&self, _email: &str) -> db::Result<Vec<String>> {
        Self::unsupported()
    }
    async fn list_users(&self) -> db::Result<Vec<User>> {
        Self::unsupported()
    }
    async fn create_user(
        &self,
        _email: &str,
        _is_super: bool,
        _location_grants: Vec<String>,
        _location_read_only_grants: Vec<String>,
    ) -> db::Result<User> {
        Self::unsupported()
    }
    async fn update_user(&self, _id: &str, _change: db::UserUpdateShape<'_>) -> db::Result<()> {
        Self::unsupported()
    }
}
