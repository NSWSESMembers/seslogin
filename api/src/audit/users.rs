//! [`db::UserStore`] for [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, User};

use super::{
    AuditingHandler, Recorded, user_create_changes, user_label_after, user_shape_is_audited,
    user_update_changes,
};

impl<D: db::Handler> db::UserStore for AuditingHandler<D> {
    async fn create_user(
        &self,
        email: &str,
        is_super: bool,
        location_grants: Vec<String>,
        location_read_only_grants: Vec<String>,
    ) -> db::Result<User> {
        let user = self
            .inner
            .create_user(email, is_super, location_grants, location_read_only_grants)
            .await?;
        self.record_create(
            AuditEntityType::User,
            &user.id,
            Some(user.email.clone()),
            vec![],
            user_create_changes(&user),
        )
        .await;
        Ok(user)
    }
    async fn update_user(&self, id: &str, change: db::UserUpdateShape<'_>) -> db::Result<()> {
        if !user_shape_is_audited(&change) {
            return self.inner.update_user(id, change).await;
        }
        let before = self.before_user(id).await;
        let changes = user_update_changes(before.as_ref(), &change);
        let label = user_label_after(before.as_ref(), &change);
        self.inner.update_user(id, change).await?;
        self.record(Recorded {
            entity_type: AuditEntityType::User,
            entity_id: id,
            action: AuditAction::Update,
            label,
            location_ids: vec![],
            changes,
        })
        .await;
        Ok(())
    }
    async fn get_users<T: AsRef<str> + Sync>(&self, ids: &[T]) -> db::Result<Vec<Option<User>>> {
        self.inner.get_users(ids).await
    }
    async fn get_user_id_by_email(&self, email: &str) -> db::Result<Vec<String>> {
        self.inner.get_user_id_by_email(email).await
    }
    async fn list_users(&self) -> db::Result<Vec<User>> {
        self.inner.list_users().await
    }
}
