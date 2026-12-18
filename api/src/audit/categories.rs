//! Auditing for categories: what a write's diff shows, and [`db::CategoryStore`] for
//! [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, Category};

use super::{AuditingHandler, Fields, Recorded, creation, diff, flag, opt_text, text};

pub(super) fn category_fields(c: &Category) -> Fields {
    Fields::default()
        .with("name", text(&c.name))
        .with("enabled", flag(c.enabled))
        .with("is_virtual", flag(c.is_virtual))
        .with("nitc_group_id", opt_text(c.nitc_group_id.as_deref()))
        .with(
            "nitc_participant_type",
            opt_text(c.nitc_participant_type.as_deref()),
        )
        .with("group_name", opt_text(c.group_name.as_deref()))
        .with("short_name", opt_text(c.short_name.as_deref()))
        .with("icon", opt_text(c.icon.as_deref()))
}

pub(super) fn category_create_changes(c: &Category) -> Vec<AuditFieldChange> {
    creation(&category_fields(c))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn category_update_changes(
    before: Option<&Category>,
    name: &str,
    enabled: bool,
    is_virtual: bool,
    nitc_group_id: Option<&str>,
    nitc_participant_type: Option<&str>,
    display: &db::CategoryDisplay,
) -> Vec<AuditFieldChange> {
    let before = before.map(category_fields).unwrap_or_default();
    let after = before
        .clone()
        .with("name", text(name))
        .with("enabled", flag(enabled))
        .with("is_virtual", flag(is_virtual))
        .with("nitc_group_id", opt_text(nitc_group_id))
        .with("nitc_participant_type", opt_text(nitc_participant_type))
        .with("group_name", opt_text(display.group_name.as_deref()))
        .with("short_name", opt_text(display.short_name.as_deref()))
        .with("icon", opt_text(display.icon.as_deref()));
    diff(&before, &after)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;
    use serde_json::json;

    #[test]
    fn category_diffs() {
        let category = Category {
            id: "c1".into(),
            name: "Training".into(),
            enabled: true,
            is_virtual: false,
            nitc_participant_type: None,
            nitc_group_id: None,
            group_name: Some("Training".into()),
            short_name: None,
            icon: None,
            created_at: 1,
            updated_at: 1,
        };
        let same = category.display();
        let changes = category_update_changes(
            Some(&category),
            "Training",
            false,
            false,
            Some("g1"),
            None,
            &same,
        );
        assert_eq!(fields(&changes), vec!["enabled", "nitc_group_id"]);

        // The display metadata is part of the diff: set, changed and cleared.
        let display = db::CategoryDisplay {
            group_name: None,
            short_name: Some("AIIMS".into()),
            icon: Some("aiims".into()),
        };
        let changes = category_update_changes(
            Some(&category),
            "Training",
            true,
            false,
            None,
            None,
            &display,
        );
        assert_eq!(fields(&changes), vec!["group_name", "short_name", "icon"]);
        assert_eq!(change(&changes, "group_name").after, None);
        assert_eq!(change(&changes, "short_name").after, Some(json!("AIIMS")));
    }
}
