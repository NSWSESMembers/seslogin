//! [`db::CategoryStore`] for [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, Category};

use super::{AuditingHandler, Recorded, category_create_changes, category_update_changes};

impl<D: db::Handler> db::CategoryStore for AuditingHandler<D> {
    async fn create_category(
        &self,
        id: Option<&str>,
        name: &str,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &db::CategoryDisplay,
    ) -> db::Result<Category> {
        let category = self
            .inner
            .create_category(
                id,
                name,
                is_virtual,
                nitc_group_id,
                nitc_participant_type,
                display,
            )
            .await?;
        self.record_create(
            AuditEntityType::Category,
            &category.id,
            Some(category.name.clone()),
            vec![],
            category_create_changes(&category),
        )
        .await;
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
        let before = self.before_category(id).await;
        let changes = category_update_changes(
            before.as_ref(),
            name,
            active,
            is_virtual,
            nitc_group_id,
            nitc_participant_type,
            display,
        );
        self.inner
            .update_category(
                id,
                name,
                active,
                is_virtual,
                nitc_group_id,
                nitc_participant_type,
                display,
            )
            .await?;
        self.record(Recorded {
            entity_type: AuditEntityType::Category,
            entity_id: id,
            action: AuditAction::Update,
            label: Some(name.to_string()),
            location_ids: vec![],
            changes,
        })
        .await;
        Ok(())
    }
    async fn list_categories(&self) -> db::Result<Vec<Category>> {
        self.inner.list_categories().await
    }
    async fn get_categories<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Category>>> {
        self.inner.get_categories(ids).await
    }
}
