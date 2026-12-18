//! [`FakeDb`]'s users.

use seslogin::db::{self, User};

use super::FakeDb;

impl db::UserStore for FakeDb {
    async fn get_users<T: AsRef<str> + Sync>(&self, ids: &[T]) -> db::Result<Vec<Option<User>>> {
        let users = self.users.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| users.get(id.as_ref()).cloned())
            .collect())
    }
    async fn update_user(&self, id: &str, change: db::UserUpdateShape<'_>) -> db::Result<()> {
        match change {
            db::UserUpdateShape::AccessTime => {
                let mut users = self.users.lock().unwrap();
                let user = users
                    .get_mut(id)
                    .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
                user.access_time = Some(seslogin::clock::now_sec());
                Ok(())
            }
            db::UserUpdateShape::Fields {
                email,
                is_super,
                is_dev,
                enabled,
                location_grants,
                location_read_only_grants,
            } => {
                let mut users = self.users.lock().unwrap();
                let user = users
                    .get_mut(id)
                    .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
                user.email = email.to_string();
                user.is_super = is_super;
                user.is_dev = is_dev;
                user.enabled = enabled;
                user.location_grants = location_grants;
                if let Some(grants) = location_read_only_grants {
                    user.location_read_only_grants = grants;
                }
                user.updated_at = seslogin::clock::now_sec();
                Ok(())
            }
            db::UserUpdateShape::EmailConfig { email_config } => {
                let mut users = self.users.lock().unwrap();
                let user = users
                    .get_mut(id)
                    .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
                user.email_config = email_config;
                Ok(())
            }
            db::UserUpdateShape::DisaggregateVirtualPeriods { value } => {
                let mut users = self.users.lock().unwrap();
                let user = users
                    .get_mut(id)
                    .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
                user.disaggregate_virtual_periods = value;
                Ok(())
            }
        }
    }
    // Everything below is untouched by the OAuth-flow tests. `list_users`,
    // `create_user`, `get_locations`, and `list_locations` are also used by
    // the MCP tool tests (`tests/mcp.rs`), which run real `users`/`createUser`/
    // `updateUser`/`locations` GraphQL documents the same way the OAuth grant
    // tests run theirs.
    async fn get_user_id_by_email(&self, email: &str) -> db::Result<Vec<String>> {
        Ok(self
            .users
            .lock()
            .unwrap()
            .values()
            .filter(|u| u.email == email)
            .map(|u| u.id.clone())
            .collect())
    }
    async fn list_users(&self) -> db::Result<Vec<User>> {
        Ok(self.users.lock().unwrap().values().cloned().collect())
    }
    async fn create_user(
        &self,
        email: &str,
        is_super: bool,
        location_grants: Vec<String>,
        location_read_only_grants: Vec<String>,
    ) -> db::Result<User> {
        let now = seslogin::clock::now_sec();
        let user = User {
            id: seslogin::dynamodb::new_id(),
            email: email.to_string(),
            is_super,
            is_dev: false,
            enabled: true,
            location_grants,
            location_read_only_grants,
            access_time: None,
            email_config: serde_json::Map::new(),
            disaggregate_virtual_periods: false,
            created_at: now,
            updated_at: now,
        };
        self.users
            .lock()
            .unwrap()
            .insert(user.id.clone(), user.clone());
        Ok(user)
    }
}
