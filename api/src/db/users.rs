//! Users: the `user` table, one row per admin site user. The row type, the write
//! shapes and [`UserStore`], the slice of the database that stores them.

use super::{HasID, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub id: String,
    pub email: String,
    pub is_super: bool,
    pub is_dev: bool,
    pub enabled: bool,
    /// Locations where the user is an Admin (read and write).
    pub location_grants: Vec<String>,
    /// Locations where the user is Read only: they can view but not change.
    /// Disjoint from `location_grants`.
    pub location_read_only_grants: Vec<String>,
    pub access_time: Option<u64>,
    pub email_config: serde_json::Map<String, serde_json::Value>,
    pub disaggregate_virtual_periods: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

impl HasID for User {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UserUpdateShape<'a> {
    Fields {
        email: &'a str,
        is_super: bool,
        is_dev: bool,
        enabled: bool,
        location_grants: Vec<String>,
        /// `None` leaves the stored read-only grants unchanged.
        location_read_only_grants: Option<Vec<String>>,
    },
    AccessTime,
    EmailConfig {
        email_config: serde_json::Map<String, serde_json::Value>,
    },
    DisaggregateVirtualPeriods {
        value: bool,
    },
}

/// The `user` table: admin site users. One of the domain traits [`super::Handler`] is made of.
pub trait UserStore: Sync {
    fn get_users<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<User>>>> + Send;
    /// Returns the IDs of every user with this email. Expected to be at most one;
    /// returns multiple only when the uniqueness invariant has been violated.
    fn get_user_id_by_email(&self, email: &str)
    -> impl Future<Output = Result<Vec<String>>> + Send;
    fn list_users(&self) -> impl Future<Output = Result<Vec<User>>> + Send;
    fn create_user(
        &self,
        email: &str,
        is_super: bool,
        location_grants: Vec<String>,
        location_read_only_grants: Vec<String>,
    ) -> impl Future<Output = Result<User>> + Send;
    fn update_user(
        &self,
        id: &str,
        change: UserUpdateShape<'_>,
    ) -> impl Future<Output = Result<()>> + Send;
}
