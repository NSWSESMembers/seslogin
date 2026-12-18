//! [`FakeDb`]'s NITC groups and tags.

use std::sync::atomic::Ordering;

use seslogin::db;

use super::FakeDb;

impl db::NitcGroupStore for FakeDb {
    async fn get_nitc_group(&self, id: &str) -> db::Result<Option<db::NitcGroup>> {
        self.get_nitc_group_calls.fetch_add(1, Ordering::Relaxed);
        Ok(self.nitc_groups.lock().unwrap().get(id).cloned())
    }
    async fn get_nitc_groups<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::NitcGroup>>> {
        self.get_nitc_group_calls.fetch_add(1, Ordering::Relaxed);
        let groups = self.nitc_groups.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| groups.get(id.as_ref()).cloned())
            .collect())
    }
    async fn list_nitc_groups(&self) -> db::Result<Vec<db::NitcGroup>> {
        Ok(self.nitc_groups.lock().unwrap().values().cloned().collect())
    }
    async fn create_nitc_group(
        &self,
        id: Option<&str>,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> db::Result<db::NitcGroup> {
        let id = id
            .map(str::to_string)
            .unwrap_or_else(seslogin::dynamodb::new_id);
        let group = db::NitcGroup {
            id: id.clone(),
            nitc_type: nitc_type.to_string(),
            nitc_tag_ids: nitc_tag_ids.to_vec(),
            created_at: Some(seslogin::clock::now_sec()),
            updated_at: Some(seslogin::clock::now_sec()),
        };
        self.nitc_groups.lock().unwrap().insert(id, group.clone());
        Ok(group)
    }
    async fn update_nitc_group(
        &self,
        id: &str,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> db::Result<()> {
        let mut groups = self.nitc_groups.lock().unwrap();
        let group = groups
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        group.nitc_type = nitc_type.to_string();
        group.nitc_tag_ids = nitc_tag_ids.to_vec();
        Ok(())
    }
    async fn delete_nitc_group(&self, id: &str) -> db::Result<()> {
        self.nitc_groups.lock().unwrap().remove(id);
        Ok(())
    }
    async fn list_nitc_tags(&self) -> db::Result<Vec<db::NitcTag>> {
        self.list_nitc_tags_calls.fetch_add(1, Ordering::Relaxed);
        Ok(self.nitc_tags.lock().unwrap().clone())
    }
    async fn put_nitc_tag(&self, _tag: &db::NitcTag) -> db::Result<()> {
        Ok(())
    }
}
