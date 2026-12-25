//! Auditing for locations: what a write's diff shows, and [`db::LocationStore`] for
//! [`AuditingHandler`].

use serde_json::{Value, json};

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, Location};

use super::{
    AuditingHandler, Fields, Recorded, creation, diff, flag, json_text, opt_num, opt_text, text,
};

pub(super) fn location_fields(l: &Location) -> Fields {
    Fields::default()
        .with("name", text(&l.name))
        .with("enabled", flag(l.enabled))
        .with("nitc_enabled", opt_num(l.nitc_enabled))
        .with("nitc_complete_on_export", flag(l.nitc_complete_on_export))
        .with("gamification_enabled", flag(l.gamification_enabled))
        .with("badge_emails_enabled", flag(l.badge_emails_enabled))
        .with(
            "sign_out_reminders_enabled",
            flag(l.sign_out_reminders_enabled),
        )
        .with(
            "ses_api_headquarters_id",
            opt_text(l.ses_api_headquarters_id.as_deref()),
        )
        .with_ses_details(&l.ses_details)
        .with_directory_details(&l.directory_details)
        .with("accreditations", json_text(l.accreditations.as_deref()))
}

impl Fields {
    fn with_ses_details(mut self, d: &db::LocationSesDetails) -> Self {
        self.set("code", opt_text(d.code.as_deref()));
        self.set("latitude", d.latitude.map(|v| json!(v)));
        self.set("longitude", d.longitude.map(|v| json!(v)));
        self.set("zone_location_id", opt_text(d.zone_location_id.as_deref()));
        self
    }

    fn with_directory_details(mut self, d: &db::LocationDirectoryDetails) -> Self {
        self.set("ses_directory_entity_id", opt_text(d.entity_id.as_deref()));
        self.set("address", d.address.as_ref().map(address));
        self.set("postal_address", d.postal_address.as_ref().map(address));
        self.set("email", opt_text(d.email.as_deref()));
        self.set("phone", opt_text(d.phone.as_deref()));
        self
    }
}

/// An address as the one-line form the directory gives, or its parts joined when it
/// gave none.
pub(super) fn address(a: &db::LocationAddress) -> Value {
    let formatted = a.formatted.clone().unwrap_or_else(|| {
        [&a.line1, &a.line2, &a.suburb, &a.state, &a.postcode]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    });
    Value::String(formatted)
}

pub(super) fn location_create_changes(l: &Location) -> Vec<AuditFieldChange> {
    creation(&location_fields(l))
}

/// Whether `update_location` with this shape is audited. `LastSyncTime` is the member
/// sync's heartbeat and is not.
pub(super) fn location_shape_is_audited(shape: &db::LocationUpdateShape<'_>) -> bool {
    !matches!(shape, db::LocationUpdateShape::LastSyncTime { .. })
}

pub(super) fn location_update_changes(
    before: Option<&Location>,
    shape: &db::LocationUpdateShape<'_>,
) -> Vec<AuditFieldChange> {
    let before = before.map(location_fields).unwrap_or_default();
    let mut after = before.clone();
    match shape {
        db::LocationUpdateShape::Fields {
            name,
            enabled,
            nitc_enabled,
            nitc_complete_on_export,
            gamification_enabled,
            badge_emails_enabled,
            sign_out_reminders_enabled,
        } => {
            after.set("name", text(name));
            after.set("enabled", flag(*enabled));
            after.set("nitc_enabled", opt_num(*nitc_enabled));
            if let Some(complete) = nitc_complete_on_export {
                after.set("nitc_complete_on_export", flag(*complete));
            }
            if let Some(gamification) = gamification_enabled {
                after.set("gamification_enabled", flag(*gamification));
            }
            if let Some(badge_emails) = badge_emails_enabled {
                after.set("badge_emails_enabled", flag(*badge_emails));
            }
            if let Some(reminders) = sign_out_reminders_enabled {
                after.set("sign_out_reminders_enabled", flag(*reminders));
            }
        }
        db::LocationUpdateShape::LastSyncTime { .. } => {}
        db::LocationUpdateShape::Name { name } => {
            after.set("name", text(name));
        }
        db::LocationUpdateShape::SesDetails { details, directory } => {
            after = after.with_ses_details(details);
            if let Some(directory) = directory {
                after = after.with_directory_details(directory);
            }
        }
        db::LocationUpdateShape::Accreditations { accreditations } => {
            after.set("accreditations", json_text(*accreditations));
        }
    }
    diff(&before, &after)
}

pub(super) fn location_label_after(
    before: Option<&Location>,
    shape: &db::LocationUpdateShape<'_>,
) -> Option<String> {
    match shape {
        db::LocationUpdateShape::Fields { name, .. } | db::LocationUpdateShape::Name { name } => {
            Some(name.to_string())
        }
        _ => before.map(|l| l.name.clone()),
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;
    use serde_json::json;

    fn location() -> Location {
        Location {
            id: "loc-a".to_string(),
            name: "Unit A".to_string(),
            enabled: true,
            nitc_enabled: None,
            nitc_complete_on_export: true,
            gamification_enabled: false,
            badge_emails_enabled: false,
            sign_out_reminders_enabled: false,
            ses_api_headquarters_id: Some("77".to_string()),
            last_successful_member_sync: Some(5),
            synced_members: Some(40),
            ses_details: Default::default(),
            directory_details: Default::default(),
            accreditations: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn location_updates_ignore_the_sync_heartbeat() {
        assert!(!location_shape_is_audited(
            &db::LocationUpdateShape::LastSyncTime {
                time: 9,
                synced_members: 41,
            }
        ));
        let changes = location_update_changes(
            Some(&location()),
            &db::LocationUpdateShape::Name { name: "Unit Alpha" },
        );
        assert_eq!(fields(&changes), vec!["name"]);

        let changes = location_update_changes(
            Some(&location()),
            &db::LocationUpdateShape::Fields {
                name: "Unit A",
                enabled: false,
                nitc_enabled: Some(123),
                nitc_complete_on_export: None,
                gamification_enabled: None,
                badge_emails_enabled: None,
                sign_out_reminders_enabled: None,
            },
        );
        assert_eq!(fields(&changes), vec!["enabled", "nitc_enabled"]);
        // `last_successful_member_sync` is the heartbeat, never part of the diff.
        assert!(
            !fields(&location_create_changes(&location())).contains(&"last_successful_member_sync")
        );
    }

    #[test]
    fn location_ses_details_diff_only_what_changed() {
        let details = db::LocationSesDetails {
            code: Some("ABD".into()),
            latitude: Some(-32.17),
            longitude: None,
            ..Default::default()
        };
        let directory = db::LocationDirectoryDetails {
            entity_id: Some("70000047".into()),
            address: Some(db::LocationAddress {
                line1: Some("1 Example St".into()),
                formatted: Some("1 Example St, EXAMPLETOWN NSW 2000".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let changes = location_update_changes(
            Some(&location()),
            &db::LocationUpdateShape::SesDetails {
                details: &details,
                directory: Some(&directory),
            },
        );
        assert_eq!(
            fields(&changes),
            vec!["code", "latitude", "ses_directory_entity_id", "address"]
        );
        assert_eq!(
            changes[3].after,
            Some(json!("1 Example St, EXAMPLETOWN NSW 2000"))
        );

        // Without the directory, its fields are left out of the diff entirely.
        let mut before = location();
        before.directory_details = directory.clone();
        let changes = location_update_changes(
            Some(&before),
            &db::LocationUpdateShape::SesDetails {
                details: &details,
                directory: None,
            },
        );
        assert_eq!(fields(&changes), vec!["code", "latitude"]);

        let changes = location_update_changes(
            Some(&location()),
            &db::LocationUpdateShape::Accreditations {
                accreditations: Some(r#"[{"type":"GLR","status":"Not Applicable"}]"#),
            },
        );
        assert_eq!(fields(&changes), vec!["accreditations"]);
        assert_eq!(
            changes[0].after,
            Some(json!([{"type": "GLR", "status": "Not Applicable"}]))
        );
    }
}
