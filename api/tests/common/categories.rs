//! [`FakeDb`]'s categories.

use seslogin::db;

use super::FakeDb;

impl db::CategoryStore for FakeDb {
    async fn list_categories(&self) -> db::Result<Vec<db::Category>> {
        Ok(self.categories.lock().unwrap().values().cloned().collect())
    }
    async fn get_categories<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::Category>>> {
        let categories = self.categories.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| categories.get(id.as_ref()).cloned())
            .collect())
    }
    async fn create_category(
        &self,
        id: Option<&str>,
        name: &str,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &db::CategoryDisplay,
    ) -> db::Result<db::Category> {
        let id = id
            .map(str::to_string)
            .unwrap_or_else(seslogin::dynamodb::new_id);
        let category = db::Category {
            id: id.clone(),
            name: name.to_string(),
            enabled: true,
            is_virtual,
            nitc_participant_type: nitc_participant_type.map(str::to_string),
            nitc_group_id: nitc_group_id.map(str::to_string),
            group_name: display.group_name.clone(),
            short_name: display.short_name.clone(),
            icon: display.icon.clone(),
            created_at: seslogin::clock::now_sec(),
            updated_at: seslogin::clock::now_sec(),
        };
        self.categories.lock().unwrap().insert(id, category.clone());
        Ok(category)
    }
    #[allow(clippy::too_many_arguments)]
    async fn update_category(
        &self,
        id: &str,
        name: &str,
        active: bool,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &db::CategoryDisplay,
    ) -> db::Result<()> {
        let mut categories = self.categories.lock().unwrap();
        let category = categories
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        category.name = name.to_string();
        category.enabled = active;
        category.is_virtual = is_virtual;
        category.nitc_group_id = nitc_group_id.map(str::to_string);
        category.nitc_participant_type = nitc_participant_type.map(str::to_string);
        category.group_name = display.group_name.clone();
        category.short_name = display.short_name.clone();
        category.icon = display.icon.clone();
        Ok(())
    }
}
