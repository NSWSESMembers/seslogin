use crate::db;

use super::Handler;

impl db::NitcGroupStore for Handler {
    async fn get_nitc_group(&self, _id: &str) -> db::Result<Option<db::NitcGroup>> {
        Self::unsupported()
    }
    async fn get_nitc_groups<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<db::NitcGroup>>> {
        Self::unsupported()
    }
    async fn list_nitc_groups(&self) -> db::Result<Vec<db::NitcGroup>> {
        Self::unsupported()
    }
    async fn create_nitc_group(
        &self,
        _id: Option<&str>,
        _nitc_type: &str,
        _nitc_tag_ids: &[i32],
    ) -> db::Result<db::NitcGroup> {
        Self::unsupported()
    }
    async fn update_nitc_group(
        &self,
        _id: &str,
        _nitc_type: &str,
        _nitc_tag_ids: &[i32],
    ) -> db::Result<()> {
        Self::unsupported()
    }
    async fn delete_nitc_group(&self, _id: &str) -> db::Result<()> {
        Self::unsupported()
    }
    async fn list_nitc_tags(&self) -> db::Result<Vec<db::NitcTag>> {
        Ok(vec![])
    }
    async fn put_nitc_tag(&self, _tag: &db::NitcTag) -> db::Result<()> {
        Ok(())
    }
}
