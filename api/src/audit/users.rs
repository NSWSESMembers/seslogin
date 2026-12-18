//! Auditing for users: what a write's diff shows, and [`db::UserStore`] for
//! [`AuditingHandler`].

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, User};

use super::{AuditingHandler, Fields, Recorded, creation, diff, flag, map, string_set, text};

pub(super) fn user_fields(u: &User) -> Fields {
    Fields::default()
        .with("email", text(&u.email))
        .with("is_super", flag(u.is_super))
        .with("is_dev", flag(u.is_dev))
        .with("enabled", flag(u.enabled))
        .with("location_grants", string_set(&u.location_grants))
        .with(
            "location_read_only_grants",
            string_set(&u.location_read_only_grants),
        )
        .with("email_config", {
            // An empty config is the default, not something worth listing.
            (!u.email_config.is_empty())
                .then(|| map(&u.email_config))
                .flatten()
        })
        .with(
            "disaggregate_virtual_periods",
            flag(u.disaggregate_virtual_periods),
        )
}

pub(super) fn user_create_changes(u: &User) -> Vec<AuditFieldChange> {
    creation(&user_fields(u))
}

/// Whether `update_user` with this shape is audited. `AccessTime` is a bookkeeping touch
/// made on authentication and is deliberately not.
pub(super) fn user_shape_is_audited(shape: &db::UserUpdateShape<'_>) -> bool {
    !matches!(shape, db::UserUpdateShape::AccessTime)
}

pub(super) fn user_update_changes(
    before: Option<&User>,
    shape: &db::UserUpdateShape<'_>,
) -> Vec<AuditFieldChange> {
    let before = before.map(user_fields).unwrap_or_default();
    let mut after = before.clone();
    match shape {
        db::UserUpdateShape::Fields {
            email,
            is_super,
            is_dev,
            enabled,
            location_grants,
            location_read_only_grants,
        } => {
            after.set("email", text(email));
            after.set("is_super", flag(*is_super));
            after.set("is_dev", flag(*is_dev));
            after.set("enabled", flag(*enabled));
            after.set("location_grants", string_set(location_grants));
            if let Some(grants) = location_read_only_grants {
                after.set("location_read_only_grants", string_set(grants));
            }
        }
        db::UserUpdateShape::AccessTime => {}
        db::UserUpdateShape::EmailConfig { email_config } => {
            after.set(
                "email_config",
                (!email_config.is_empty())
                    .then(|| map(email_config))
                    .flatten(),
            );
        }
        db::UserUpdateShape::DisaggregateVirtualPeriods { value } => {
            after.set("disaggregate_virtual_periods", flag(*value));
        }
    }
    diff(&before, &after)
}

pub(super) fn user_label_after(
    before: Option<&User>,
    shape: &db::UserUpdateShape<'_>,
) -> Option<String> {
    match shape {
        db::UserUpdateShape::Fields { email, .. } => Some(email.to_string()),
        _ => before.map(|u| u.email.clone()),
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;
    use serde_json::json;

    #[test]
    fn user_grants_compare_as_sets() {
        let same_grants_other_order = db::UserUpdateShape::Fields {
            email: "a@example.com",
            is_super: false,
            is_dev: false,
            enabled: true,
            location_grants: vec!["loc-a".into(), "loc-b".into()],
            location_read_only_grants: None,
        };
        assert!(user_update_changes(Some(&user()), &same_grants_other_order).is_empty());

        let promoted = db::UserUpdateShape::Fields {
            email: "a@example.com",
            is_super: true,
            is_dev: false,
            enabled: true,
            location_grants: vec!["loc-a".into()],
            location_read_only_grants: Some(vec!["loc-c".into()]),
        };
        let changes = user_update_changes(Some(&user()), &promoted);
        assert_eq!(
            fields(&changes),
            vec!["is_super", "location_grants", "location_read_only_grants"]
        );
        assert_eq!(
            change(&changes, "location_grants").before,
            Some(json!(["loc-a", "loc-b"]))
        );
    }

    #[test]
    fn user_access_time_is_not_audited_but_the_other_shapes_are() {
        assert!(!user_shape_is_audited(&db::UserUpdateShape::AccessTime));
        assert!(user_shape_is_audited(&db::UserUpdateShape::EmailConfig {
            email_config: serde_json::Map::new()
        }));
        assert!(user_shape_is_audited(
            &db::UserUpdateShape::DisaggregateVirtualPeriods { value: true }
        ));
    }

    #[test]
    fn user_email_config_and_disaggregation_diffs() {
        let mut config = serde_json::Map::new();
        config.insert("daily".into(), json!(true));
        let changes = user_update_changes(
            Some(&user()),
            &db::UserUpdateShape::EmailConfig {
                email_config: config,
            },
        );
        assert_eq!(fields(&changes), vec!["email_config"]);
        assert_eq!(
            change(&changes, "email_config").after,
            Some(json!({"daily": true}))
        );

        let changes = user_update_changes(
            Some(&user()),
            &db::UserUpdateShape::DisaggregateVirtualPeriods { value: true },
        );
        assert_eq!(fields(&changes), vec!["disaggregate_virtual_periods"]);
    }

    #[test]
    fn user_create_omits_empty_sets_and_labels_by_email() {
        let changes = user_create_changes(&user());
        assert_eq!(
            fields(&changes),
            vec![
                "email",
                "is_super",
                "is_dev",
                "enabled",
                "location_grants",
                "disaggregate_virtual_periods"
            ]
        );
        assert_eq!(
            user_label_after(
                Some(&user()),
                &db::UserUpdateShape::Fields {
                    email: "new@example.com",
                    is_super: false,
                    is_dev: false,
                    enabled: true,
                    location_grants: vec![],
                    location_read_only_grants: None
                }
            )
            .as_deref(),
            Some("new@example.com")
        );
    }
}
