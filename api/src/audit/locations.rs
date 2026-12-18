//! [`db::LocationStore`] for [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, Location};

use super::{
    AuditingHandler, Recorded, location_create_changes, location_label_after,
    location_shape_is_audited, location_update_changes,
};

impl<D: db::Handler> db::LocationStore for AuditingHandler<D> {
    async fn create_location(
        &self,
        name: &str,
        nitc_enabled: Option<u64>,
        ses_api_headquarters_id: Option<&str>,
    ) -> db::Result<Location> {
        let location = self
            .inner
            .create_location(name, nitc_enabled, ses_api_headquarters_id)
            .await?;
        self.record_create(
            AuditEntityType::Location,
            &location.id,
            Some(location.name.clone()),
            vec![location.id.clone()],
            location_create_changes(&location),
        )
        .await;
        Ok(location)
    }
    async fn update_location(
        &self,
        id: &str,
        change: db::LocationUpdateShape<'_>,
    ) -> db::Result<()> {
        if !location_shape_is_audited(&change) {
            return self.inner.update_location(id, change).await;
        }
        let before = self.before_location(id).await;
        let changes = location_update_changes(before.as_ref(), &change);
        let label = location_label_after(before.as_ref(), &change);
        self.inner.update_location(id, change).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::Location,
            entity_id: id,
            action: AuditAction::Update,
            label,
            location_ids: vec![id.to_string()],
            changes,
        })
        .await;
        Ok(())
    }
    async fn get_locations<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Location>>> {
        self.inner.get_locations(ids).await
    }
    async fn list_locations(&self, filter: db::ListLocationsFilter) -> db::Result<Vec<Location>> {
        self.inner.list_locations(filter).await
    }
}
