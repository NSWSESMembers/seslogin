//! Auditing for people: what a write's diff shows, and [`db::PersonStore`] for
//! [`AuditingHandler`].

use serde_json::{Value, json};

use tracing::warn;

use crate::db::{self, AuditAction, AuditEntityType, AuditFieldChange, Person};

use super::{
    AuditingHandler, Fields, Recorded, creation, diff, full_name, json_text, num, opt_num,
    opt_text, string_set, text,
};

pub(super) fn person_fields(p: &Person) -> Fields {
    Fields::default()
        .with("first_name", text(&p.first_name))
        .with("last_name", text(&p.last_name))
        .with(
            "registration_number",
            opt_text(p.registration_number.as_deref()),
        )
        .with("location_id", text(&p.location_id))
        .with(
            "ses_api_person_id",
            opt_text(p.ses_api_person_id.as_deref()),
        )
        .with("email", opt_text(p.email.as_deref()))
        .with("mobile", opt_text(p.mobile.as_deref()))
        .with("phones", json_text(p.phones.as_deref()))
        .with("preferred_name", opt_text(p.preferred_name.as_deref()))
        .with("capability_tags", json_text(p.capability_tags.as_deref()))
        .with("deleted", opt_num(p.deleted))
        .with("missing_since", opt_num(p.missing_since))
        .with(
            "signed_in_reminders_off_at",
            opt_num(p.signed_in_reminders_off_at),
        )
        .with("badge_emails_off_at", opt_num(p.badge_emails_off_at))
        .with(
            "secondary_location_ids",
            string_set(&p.secondary_location_ids),
        )
}

pub(super) fn person_create_changes(p: &Person) -> Vec<AuditFieldChange> {
    creation(&person_fields(p))
}

/// Whether `update_person` with this shape is audited. `BadgeState` is derived from the
/// member's periods and rewritten on every kiosk scan and nightly evaluation, so it is
/// bookkeeping rather than a business change.
pub(super) fn person_shape_is_audited(shape: &db::PersonUpdateShape<'_>) -> bool {
    !matches!(shape, db::PersonUpdateShape::BadgeState { .. })
}

/// What a person update does and the field changes it makes. `now` stamps the soft-delete
/// time, which the database sets itself. `Undelete` is a [`AuditAction::Restore`] and
/// `Delete` a [`AuditAction::Delete`]; everything else is an update.
pub(super) fn person_update_changes(
    before: Option<&Person>,
    shape: &db::PersonUpdateShape<'_>,
    now: u64,
) -> (AuditAction, Vec<AuditFieldChange>) {
    let before = before.map(person_fields).unwrap_or_default();
    let mut after = before.clone();
    let mut action = AuditAction::Update;
    match shape {
        db::PersonUpdateShape::Fields {
            first_name,
            last_name,
            registration_number,
        } => {
            after.set("first_name", text(first_name));
            after.set("last_name", text(last_name));
            after.set("registration_number", text(registration_number));
        }
        db::PersonUpdateShape::Location { location_id } => {
            after.set("location_id", text(location_id));
        }
        db::PersonUpdateShape::SesApiPersonId { ses_api_person_id } => {
            after.set("ses_api_person_id", opt_text(*ses_api_person_id));
        }
        db::PersonUpdateShape::Directory {
            email,
            mobile,
            phones,
            preferred_name,
            secondary_location_ids,
        } => {
            after.set("email", opt_text(*email));
            after.set("mobile", opt_text(*mobile));
            after.set("phones", json_text(*phones));
            after.set("preferred_name", opt_text(*preferred_name));
            after.set("secondary_location_ids", string_set(secondary_location_ids));
        }
        db::PersonUpdateShape::CapabilityTags { capability_tags } => {
            after.set("capability_tags", json_text(*capability_tags));
        }
        db::PersonUpdateShape::MissingSince { missing_since } => {
            after.set("missing_since", opt_num(*missing_since));
        }
        db::PersonUpdateShape::SignedInReminders { off_at } => {
            after.set("signed_in_reminders_off_at", opt_num(*off_at));
        }
        db::PersonUpdateShape::BadgeEmails { off_at } => {
            after.set("badge_emails_off_at", opt_num(*off_at));
        }
        db::PersonUpdateShape::BadgeState { .. } => {}
        db::PersonUpdateShape::Undelete => {
            action = AuditAction::Restore;
            after.set("deleted", None);
            after.set("missing_since", None);
        }
        db::PersonUpdateShape::Delete => {
            action = AuditAction::Delete;
            after.set("deleted", num(now));
            after.set("missing_since", None);
        }
    }
    (action, diff(&before, &after))
}

/// A member's units as the audit log shows them: one line per unit, e.g.
/// `"Aberdeen Unit: Member, SES Operator, SES Team Leader"`, sorted. Absent when none.
pub(super) fn person_units_summary(units: &[db::PersonUnit]) -> Option<Value> {
    let mut lines: Vec<String> = units
        .iter()
        .map(|u| {
            let name = u.entity_name.as_deref().unwrap_or(&u.entity_id);
            let held: Vec<&str> = u
                .membership_type
                .iter()
                .chain(&u.ranks)
                .chain(&u.roles)
                .chain(&u.positions)
                .map(String::as_str)
                .collect();
            if held.is_empty() {
                name.to_string()
            } else {
                format!("{name}: {}", held.join(", "))
            }
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    lines.sort();
    Some(json!(lines))
}

/// The audited change of a `replace_person_units`: a single synthetic `units` field, so
/// a member's units show as an ordinary person change rather than a kind of record of
/// their own.
pub(super) fn person_units_changes(
    before: &[db::PersonUnit],
    after: &[db::PersonUnit],
) -> Vec<AuditFieldChange> {
    diff(
        &Fields::default().with("units", person_units_summary(before)),
        &Fields::default().with("units", person_units_summary(after)),
    )
}

/// The locations a person update affects: every unit the member belongs to, primary first
/// (`Person::member_location_ids`), before and after the write. So a move records both
/// the old and the new primary unit, and a directory write that adds or drops a secondary unit
/// reaches the units gained and the units lost. The after-state is derived from the
/// shape, so no extra read is needed.
pub(super) fn person_update_locations(
    before: Option<&Person>,
    shape: &db::PersonUpdateShape<'_>,
) -> Vec<String> {
    let mut locations: Vec<String> = before
        .map(|p| {
            p.member_location_ids()
                .into_iter()
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let mut add = |id: &str| {
        if !id.is_empty() && !locations.iter().any(|l| l == id) {
            locations.push(id.to_string());
        }
    };
    match shape {
        db::PersonUpdateShape::Location { location_id } => add(location_id),
        db::PersonUpdateShape::Directory {
            secondary_location_ids,
            ..
        } => secondary_location_ids.iter().for_each(|id| add(id)),
        _ => {}
    }
    locations
}

pub(super) fn person_label_after(
    before: Option<&Person>,
    shape: &db::PersonUpdateShape<'_>,
) -> Option<String> {
    match shape {
        db::PersonUpdateShape::Fields {
            first_name,
            last_name,
            ..
        } => Some(full_name(first_name, last_name)),
        _ => before.map(|p| full_name(&p.first_name, &p.last_name)),
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::test_support::*;
    use serde_json::json;

    #[test]
    fn person_create_lists_every_set_field_with_no_before() {
        let changes = person_create_changes(&person());
        assert_eq!(
            fields(&changes),
            vec![
                "first_name",
                "last_name",
                "registration_number",
                "location_id"
            ]
        );
        assert!(changes.iter().all(|c| c.before.is_none()));
        assert_eq!(change(&changes, "first_name").after, Some(json!("Alice")));
    }

    #[test]
    fn person_fields_update_emits_only_what_differs() {
        let (action, changes) = person_update_changes(
            Some(&person()),
            &db::PersonUpdateShape::Fields {
                first_name: "Alice",
                last_name: "Andersen",
                registration_number: "1001",
            },
            100,
        );
        assert_eq!(action, AuditAction::Update);
        assert_eq!(
            changes,
            vec![AuditFieldChange {
                field: "last_name".into(),
                before: Some(json!("Anderson")),
                after: Some(json!("Andersen")),
            }]
        );
    }

    #[test]
    fn person_update_with_no_before_lists_the_new_values_alone() {
        let (_, changes) = person_update_changes(
            None,
            &db::PersonUpdateShape::Directory {
                email: Some("a@example.com"),
                mobile: None,
                phones: None,
                preferred_name: None,
                secondary_location_ids: &[],
            },
            100,
        );
        assert_eq!(
            changes,
            vec![AuditFieldChange {
                field: "email".into(),
                before: None,
                after: Some(json!("a@example.com")),
            }]
        );
    }

    #[test]
    fn person_secondary_units_are_diffed_as_a_sorted_list() {
        let mut p = person();
        p.secondary_location_ids = vec!["loc-b".into()];
        let set = ["loc-c".to_string(), "loc-b".to_string()];
        let (_, changes) = person_update_changes(
            Some(&p),
            &db::PersonUpdateShape::Directory {
                email: None,
                mobile: None,
                phones: None,
                preferred_name: None,
                secondary_location_ids: &set,
            },
            100,
        );
        assert_eq!(
            change(&changes, "secondary_location_ids").before,
            Some(json!(["loc-b"]))
        );
        assert_eq!(
            change(&changes, "secondary_location_ids").after,
            Some(json!(["loc-b", "loc-c"]))
        );
    }

    #[test]
    fn person_optional_fields_clear_to_none() {
        let mut p = person();
        p.email = Some("a@example.com".into());
        p.ses_api_person_id = Some("ses-1".into());
        p.missing_since = Some(50);

        let (_, changes) = person_update_changes(
            Some(&p),
            &db::PersonUpdateShape::Directory {
                email: None,
                mobile: None,
                phones: None,
                preferred_name: None,
                secondary_location_ids: &[],
            },
            100,
        );
        assert_eq!(
            change(&changes, "email").before,
            Some(json!("a@example.com"))
        );
        assert_eq!(change(&changes, "email").after, None);

        let (_, changes) = person_update_changes(
            Some(&p),
            &db::PersonUpdateShape::SesApiPersonId {
                ses_api_person_id: None,
            },
            100,
        );
        assert_eq!(fields(&changes), vec!["ses_api_person_id"]);

        let (_, changes) = person_update_changes(
            Some(&p),
            &db::PersonUpdateShape::CapabilityTags {
                capability_tags: Some(r#"[{"id":613,"name":"JR"}]"#),
            },
            100,
        );
        assert_eq!(fields(&changes), vec!["capability_tags"]);
        assert_eq!(
            change(&changes, "capability_tags").after,
            Some(json!([{"id": 613, "name": "JR"}]))
        );

        let (_, changes) = person_update_changes(
            Some(&p),
            &db::PersonUpdateShape::MissingSince {
                missing_since: None,
            },
            100,
        );
        assert_eq!(change(&changes, "missing_since").before, Some(json!(50)));
        assert_eq!(change(&changes, "missing_since").after, None);
    }

    #[test]
    fn person_delete_and_undelete_are_a_delete_and_a_restore() {
        let mut p = person();
        p.missing_since = Some(50);
        let (action, changes) =
            person_update_changes(Some(&p), &db::PersonUpdateShape::Delete, 100);
        assert_eq!(action, AuditAction::Delete);
        assert_eq!(change(&changes, "deleted").after, Some(json!(100)));
        // The missing marker never outlives the live row.
        assert_eq!(change(&changes, "missing_since").after, None);

        p.deleted = Some(100);
        p.missing_since = None;
        let (action, changes) =
            person_update_changes(Some(&p), &db::PersonUpdateShape::Undelete, 200);
        assert_eq!(action, AuditAction::Restore);
        assert_eq!(fields(&changes), vec!["deleted"]);
        assert_eq!(change(&changes, "deleted").before, Some(json!(100)));
        assert_eq!(change(&changes, "deleted").after, None);
    }

    #[test]
    fn a_person_move_affects_both_locations() {
        let shape = db::PersonUpdateShape::Location {
            location_id: "loc-b",
        };
        assert_eq!(
            person_update_locations(Some(&person()), &shape),
            vec!["loc-a".to_string(), "loc-b".to_string()]
        );
        // Without a readable before only the destination is known.
        assert_eq!(
            person_update_locations(None, &shape),
            vec!["loc-b".to_string()]
        );
        // Anything else stays where it is.
        assert_eq!(
            person_update_locations(Some(&person()), &db::PersonUpdateShape::Delete),
            vec!["loc-a".to_string()]
        );
    }

    #[test]
    fn a_person_entry_is_filed_at_every_unit_the_member_belongs_to() {
        let mut p = person();
        p.secondary_location_ids = vec!["loc-b".into(), "loc-a".into()];
        let ids = |shape: &db::PersonUpdateShape<'_>| person_update_locations(Some(&p), shape);
        let both = vec!["loc-a".to_string(), "loc-b".to_string()];
        // Primary first, secondaries after, deduped.
        assert_eq!(ids(&db::PersonUpdateShape::Delete), both);
        assert_eq!(ids(&db::PersonUpdateShape::Undelete), both);
        // A move adds the new primary unit to the existing units.
        assert_eq!(
            ids(&db::PersonUpdateShape::Location {
                location_id: "loc-c"
            }),
            vec![
                "loc-a".to_string(),
                "loc-b".to_string(),
                "loc-c".to_string()
            ]
        );
    }

    #[test]
    fn a_directory_write_reaches_units_gained_and_lost() {
        let mut p = person();
        p.secondary_location_ids = vec!["loc-b".into()];
        let gained = ["loc-c".to_string()];
        let shape = db::PersonUpdateShape::Directory {
            email: None,
            mobile: None,
            phones: None,
            preferred_name: None,
            secondary_location_ids: &gained,
        };
        // loc-b is lost, loc-c gained: both are in the entry, as is the primary unit.
        assert_eq!(
            person_update_locations(Some(&p), &shape),
            vec![
                "loc-a".to_string(),
                "loc-b".to_string(),
                "loc-c".to_string()
            ]
        );
        // A member with no secondary units is filed at the primary unit only.
        assert_eq!(
            person_update_locations(Some(&person()), &db::PersonUpdateShape::Delete),
            vec!["loc-a".to_string()]
        );
    }

    #[test]
    fn person_labels_follow_the_name_after_the_write() {
        assert_eq!(
            person_label_after(
                Some(&person()),
                &db::PersonUpdateShape::Fields {
                    first_name: "Alicia",
                    last_name: "Anderson",
                    registration_number: "1001"
                }
            )
            .as_deref(),
            Some("Alicia Anderson")
        );
        assert_eq!(
            person_label_after(Some(&person()), &db::PersonUpdateShape::Delete).as_deref(),
            Some("Alice Anderson")
        );
        assert_eq!(full_name("", "Solo"), "Solo");
    }

    #[test]
    fn person_units_are_audited_as_one_summary_field() {
        let unit = |entity: &str, name: &str, roles: &[&str]| db::PersonUnit {
            person_id: "p1".into(),
            entity_id: entity.into(),
            entity_name: Some(name.into()),
            membership_type: Some("Member".into()),
            ranks: vec!["SES Operator".into()],
            roles: roles.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        };
        let before = vec![unit("70000047", "Aberdeen Unit", &[])];
        let after = vec![
            unit("70000099", "Hume - HMC", &[]),
            unit("70000047", "Aberdeen Unit", &["SES Team Leader"]),
        ];
        let changes = person_units_changes(&before, &after);
        assert_eq!(fields(&changes), vec!["units"]);
        assert_eq!(
            changes[0].before,
            Some(json!(["Aberdeen Unit: Member, SES Operator"]))
        );
        assert_eq!(
            changes[0].after,
            Some(json!([
                "Aberdeen Unit: Member, SES Operator, SES Team Leader",
                "Hume - HMC: Member, SES Operator"
            ]))
        );
        assert!(person_units_changes(&after, &after).is_empty());
        assert_eq!(person_units_changes(&before, &[])[0].after, None);

        // A row whose location or primary flag changed, and nothing else, is not news.
        let mut moved = before.clone();
        moved[0].location_id = Some("loc1".into());
        moved[0].is_primary = true;
        assert!(person_units_changes(&before, &moved).is_empty());
    }

    #[test]
    fn person_directory_shape_diffs_its_four_fields() {
        let mut p = person();
        p.email = Some("a@example.test".into());
        let (_, changes) = person_update_changes(
            Some(&p),
            &db::PersonUpdateShape::Directory {
                email: Some("a@example.test"),
                mobile: Some("+61400000001"),
                phones: Some(r#"[{"number":"+61400000001","types":["SMS"]}]"#),
                preferred_name: None,
                secondary_location_ids: &[],
            },
            100,
        );
        assert_eq!(fields(&changes), vec!["mobile", "phones"]);
        assert_eq!(
            change(&changes, "phones").after,
            Some(json!([{"number": "+61400000001", "types": ["SMS"]}]))
        );
    }
}
