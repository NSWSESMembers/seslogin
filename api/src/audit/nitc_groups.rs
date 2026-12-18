//! [`db::NitcGroupStore`] for [`AuditingHandler`].

use tracing::warn;

use crate::db::{self, AuditAction, AuditEntityType};

use super::{
    AuditingHandler, Recorded, diff, nitc_group_fields, nitc_group_update_changes, nitc_tag_fields,
    removal,
};

impl<D: db::Handler> db::NitcGroupStore for AuditingHandler<D> {
    async fn create_nitc_group(
        &self,
        id: Option<&str>,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> db::Result<db::NitcGroup> {
        let group = self
            .inner
            .create_nitc_group(id, nitc_type, nitc_tag_ids)
            .await?;
        self.record_create(
            AuditEntityType::NitcGroup,
            &group.id,
            Some(group.nitc_type.clone()),
            vec![],
            nitc_group_update_changes(None, &group.nitc_type, &group.nitc_tag_ids),
        )
        .await;
        Ok(group)
    }
    async fn update_nitc_group(
        &self,
        id: &str,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> db::Result<()> {
        let before = self.before("NITC group", id, self.inner.get_nitc_group(id).await);
        let changes = nitc_group_update_changes(before.as_ref(), nitc_type, nitc_tag_ids);
        self.inner
            .update_nitc_group(id, nitc_type, nitc_tag_ids)
            .await?;
        self.record(Recorded {
            entity_type: AuditEntityType::NitcGroup,
            entity_id: id,
            action: AuditAction::Update,
            label: Some(nitc_type.to_string()),
            location_ids: vec![],
            changes,
        })
        .await;
        Ok(())
    }
    async fn delete_nitc_group(&self, id: &str) -> db::Result<()> {
        let existing = self.inner.get_nitc_group(id).await;
        self.inner.delete_nitc_group(id).await?;
        let (label, changes) = match existing {
            // Deleting a group that was not there removed nothing.
            Ok(None) => return Ok(()),
            Ok(Some(group)) => (
                Some(group.nitc_type.clone()),
                removal(&nitc_group_fields(&group.nitc_type, &group.nitc_tag_ids)),
            ),
            Err(e) => {
                warn!("audit: could not read NITC group {id} before deleting it: {e}");
                (None, vec![])
            }
        };
        self.record(Recorded {
            entity_type: AuditEntityType::NitcGroup,
            entity_id: id,
            action: AuditAction::Delete,
            label,
            location_ids: vec![],
            changes,
        })
        .await;
        Ok(())
    }
    async fn put_nitc_tag(&self, tag: &db::NitcTag) -> db::Result<()> {
        // There is no get-by-id for tags, so this scans the (small) table — fine for the
        // one tool that writes tags, `load-nitc-tags`.
        let existing = match self.inner.list_nitc_tags().await {
            Ok(tags) => tags.into_iter().find(|t| t.id == tag.id),
            Err(e) => {
                warn!(
                    "audit: could not list NITC tags before writing tag {}: {e}",
                    tag.id
                );
                None
            }
        };
        self.inner.put_nitc_tag(tag).await?;
        let before = existing.as_ref().map(nitc_tag_fields).unwrap_or_default();
        self.record(Recorded {
            entity_type: AuditEntityType::NitcTag,
            entity_id: &tag.id.to_string(),
            action: if existing.is_some() {
                AuditAction::Update
            } else {
                AuditAction::Create
            },
            label: Some(tag.name.clone()),
            location_ids: vec![],
            changes: diff(&before, &nitc_tag_fields(tag)),
        })
        .await;
        Ok(())
    }
    async fn get_nitc_group(&self, id: &str) -> db::Result<Option<db::NitcGroup>> {
        self.inner.get_nitc_group(id).await
    }
    async fn list_nitc_groups(&self) -> db::Result<Vec<db::NitcGroup>> {
        self.inner.list_nitc_groups().await
    }
    async fn list_nitc_tags(&self) -> db::Result<Vec<db::NitcTag>> {
        self.inner.list_nitc_tags().await
    }
}
