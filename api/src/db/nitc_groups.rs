//! NITC groups and tags: the `nitc_group` and `nitc_tag` tables. The row types and
//! [`NitcGroupStore`], the slice of the database that stores them.

use super::{HasID, Result};

/// NITC topic group configuration: type, tags. Location fields are fetched separately.
#[derive(Clone, Debug)]
pub struct NitcGroup {
    pub id: String,
    pub nitc_type: String,
    pub nitc_tag_ids: Vec<i32>,
    pub created_at: Option<u64>,
    pub updated_at: Option<u64>,
}

impl HasID for NitcGroup {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Clone, Debug)]
pub struct NitcTag {
    pub id: i32,
    pub name: String,
    pub primary_activity_name: String,
}

/// The `nitc_group` and `nitc_tag` tables: how categories map to Beacon NITCs. One of the
/// domain traits [`super::Handler`] is made of.
pub trait NitcGroupStore: Sync {
    /// Fetch NITC group configuration (type, tags) by ID.
    fn get_nitc_group(&self, id: &str) -> impl Future<Output = Result<Option<NitcGroup>>> + Send;
    /// Batch form of [`NitcGroupStore::get_nitc_group`]: one entry per id, in the order given.
    fn get_nitc_groups<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<NitcGroup>>>> + Send;
    fn list_nitc_groups(&self) -> impl Future<Output = Result<Vec<NitcGroup>>> + Send;
    fn create_nitc_group(
        &self,
        id: Option<&str>,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> impl Future<Output = Result<NitcGroup>> + Send;
    fn update_nitc_group(
        &self,
        id: &str,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> impl Future<Output = Result<()>> + Send;
    fn delete_nitc_group(&self, id: &str) -> impl Future<Output = Result<()>> + Send;
    fn list_nitc_tags(&self) -> impl Future<Output = Result<Vec<NitcTag>>> + Send;
    fn put_nitc_tag(&self, tag: &NitcTag) -> impl Future<Output = Result<()>> + Send;
}
