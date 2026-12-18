//! [`db::PersonStore`] for [`AuditingHandler`].

use tracing::warn;

use crate::db::{self, AuditAction, AuditEntityType, Person};

use super::{
    AuditingHandler, Recorded, full_name, person_create_changes, person_label_after,
    person_shape_is_audited, person_units_changes, person_update_changes, person_update_locations,
};

impl<D: db::Handler> db::PersonStore for AuditingHandler<D> {
    async fn create_person(
        &self,
        location_id: &str,
        first_name: &str,
        last_name: &str,
        registration_number: &str,
    ) -> db::Result<Person> {
        let person = self
            .inner
            .create_person(location_id, first_name, last_name, registration_number)
            .await?;
        self.record_create(
            AuditEntityType::Person,
            &person.id,
            Some(full_name(&person.first_name, &person.last_name)),
            person
                .member_location_ids()
                .into_iter()
                .map(String::from)
                .collect(),
            person_create_changes(&person),
        )
        .await;
        Ok(person)
    }
    async fn update_person(&self, id: &str, change: db::PersonUpdateShape<'_>) -> db::Result<()> {
        if !person_shape_is_audited(&change) {
            return self.inner.update_person(id, change).await;
        }
        let before = self.before_person(id).await;
        let (action, changes) =
            person_update_changes(before.as_ref(), &change, crate::clock::now_sec());
        let location_ids = person_update_locations(before.as_ref(), &change);
        let label = person_label_after(before.as_ref(), &change);
        self.inner.update_person(id, change).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::Person,
            entity_id: id,
            action,
            label,
            location_ids,
            changes,
        })
        .await;
        Ok(())
    }
    // Not audited: the key is derived from the email, which is audited when it is set.
    async fn stamp_person_email_key(&self, id: &str, email: &str) -> db::Result<()> {
        self.inner.stamp_person_email_key(id, email).await
    }
    async fn get_persons<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Person>>> {
        self.inner.get_persons(ids).await
    }
    async fn get_person_id_by_registration_number(
        &self,
        registration_number: &str,
    ) -> db::Result<Vec<String>> {
        self.inner
            .get_person_id_by_registration_number(registration_number)
            .await
    }
    async fn get_person_id_by_ses_api_person_id(
        &self,
        ses_api_person_id: &str,
    ) -> db::Result<Vec<String>> {
        self.inner
            .get_person_id_by_ses_api_person_id(ses_api_person_id)
            .await
    }
    async fn get_person_ids_by_email(&self, email: &str) -> db::Result<Vec<String>> {
        self.inner.get_person_ids_by_email(email).await
    }
    async fn list_people_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> db::Result<Vec<Person>> {
        self.inner
            .list_people_for_location(location_id, skip_deleted)
            .await
    }
    async fn list_members_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> db::Result<Vec<Person>> {
        self.inner
            .list_members_for_location(location_id, skip_deleted)
            .await
    }
    async fn scan_persons(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Person>> {
        self.inner.scan_persons(cursor, limit).await
    }
    async fn scan_person_units(&self) -> db::Result<Vec<db::PersonUnit>> {
        self.inner.scan_person_units().await
    }
    async fn list_person_units(&self, person_id: &str) -> db::Result<Vec<db::PersonUnit>> {
        self.inner.list_person_units(person_id).await
    }
    /// Recorded as one `person` update per member, with a `units` field summarising the
    /// rows before and after. Only a changed summary is recorded: a row's location or
    /// primary flag changing alone is bookkeeping that follows from other changes.
    async fn replace_person_units(
        &self,
        person_id: &str,
        units: &[db::PersonUnit],
    ) -> db::Result<()> {
        let before_units = match self.inner.list_person_units(person_id).await {
            Ok(rows) => rows,
            Err(e) => {
                warn!(
                    "audit: failed to read person_unit rows for {} before the write: {}",
                    person_id, e
                );
                Vec::new()
            }
        };
        let before = self.before_person(person_id).await;
        self.inner.replace_person_units(person_id, units).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::Person,
            entity_id: person_id,
            action: AuditAction::Update,
            label: before
                .as_ref()
                .map(|p| full_name(&p.first_name, &p.last_name)),
            location_ids: before
                .as_ref()
                .map(|p| {
                    p.member_location_ids()
                        .into_iter()
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
            changes: person_units_changes(&before_units, units),
        })
        .await;
        Ok(())
    }
}
