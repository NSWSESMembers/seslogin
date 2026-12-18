//! The `person` and `person_unit` tables: hydration and [`db::PersonStore`].

use std::collections::{HashMap, HashSet};

use anyhow::anyhow;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Error, Person, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, HydrationResult, Item, map_update_err, query_all, record_capacity,
    scan_all, sdk_err_msg, set_or_remove,
};

impl TryInto<Person> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<Person, Self::Error> {
        Ok(Person {
            id: self.id()?,
            location_id: self
                .string_field("location_id")?
                .ok_or_else(|| anyhow!("Person missing location_id"))?,
            first_name: self.string_field("first_name")?.unwrap_or_default(),
            last_name: self.string_field("last_name")?.unwrap_or_default(),
            registration_number: self.string_field("registration_number")?,
            ses_api_person_id: self.string_field("ses_api_person_id")?,
            email: self.string_field("email")?,
            mobile: self.string_field("mobile")?,
            phones: self.string_field("phones")?,
            preferred_name: self.string_field("preferred_name")?,
            // Stored as a JSON string rather than a DynamoDB map: the badge code owns
            // the shape, and round-tripping it as text keeps hydration from having to
            // mirror every nested counter as an AttributeValue. Not parsed here, so a
            // corrupt blob cannot stop the member from loading (and signing in).
            badge_state: self.string_field("badge_state")?,
            capability_tags: self.string_field("capability_tags")?,
            deleted: self
                .i64_field("deleted")?
                .map(|i| i as u64)
                .filter(|&i| i != 0),
            missing_since: self
                .i64_field("missing_since")?
                .map(|i| i as u64)
                .filter(|&i| i != 0),
            signed_in_reminders_off_at: self
                .i64_field("signed_in_reminders_off_at")?
                .map(|i| i as u64)
                .filter(|&i| i != 0),
            badge_emails_off_at: self
                .i64_field("badge_emails_off_at")?
                .map(|i| i as u64)
                .filter(|&i| i != 0),
            secondary_location_ids: {
                let mut ids = self.string_set_field("secondary_location_ids")?;
                ids.sort();
                ids
            },
            created_at: self.i64_field("created_at")?.map(|i| i as u64),
            updated_at: self.i64_field("updated_at")?.map(|i| i as u64),
        })
    }
}

impl TryInto<db::PersonUnit> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<db::PersonUnit, Self::Error> {
        Ok(db::PersonUnit {
            person_id: self
                .string_field("person_id")?
                .ok_or_else(|| anyhow!("PersonUnit missing person_id"))?,
            entity_id: self
                .string_field("entity_id")?
                .ok_or_else(|| anyhow!("PersonUnit missing entity_id"))?,
            location_id: self.string_field("location_id")?,
            entity_name: self.string_field("entity_name")?,
            entity_code: self.string_field("entity_code")?,
            zone: self.string_field("zone")?,
            membership_type: self.string_field("membership_type")?,
            ranks: sorted(self.string_set_field("ranks")?),
            roles: sorted(self.string_set_field("roles")?),
            positions: sorted(self.string_set_field("positions")?),
            is_primary: self.bool_field("is_primary")?.unwrap_or(false),
            updated_at: self.i64_field("updated_at")?.map(|i| i as u64),
        })
    }
}

/// A string set comes back in no particular order; `PersonUnit` keeps them sorted so
/// that comparing two is meaningful.
fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

/// The item for a `person_unit` row. Absent values, empty sets and a false
/// `is_primary` are left off, so the row carries only what it has.
fn person_unit_item(unit: &db::PersonUnit, now: u64) -> HashMap<String, AttributeValue> {
    let mut item = HashMap::from([
        (
            "person_id".to_string(),
            AttributeValue::S(unit.person_id.clone()),
        ),
        (
            "entity_id".to_string(),
            AttributeValue::S(unit.entity_id.clone()),
        ),
        ("updated_at".to_string(), AttributeValue::N(now.to_string())),
    ]);
    for (name, value) in [
        ("location_id", &unit.location_id),
        ("entity_name", &unit.entity_name),
        ("entity_code", &unit.entity_code),
        ("zone", &unit.zone),
        ("membership_type", &unit.membership_type),
    ] {
        if let Some(v) = value {
            item.insert(name.to_string(), AttributeValue::S(v.clone()));
        }
    }
    for (name, values) in [
        ("ranks", &unit.ranks),
        ("roles", &unit.roles),
        ("positions", &unit.positions),
    ] {
        if !values.is_empty() {
            item.insert(name.to_string(), AttributeValue::Ss(values.clone()));
        }
    }
    if unit.is_primary {
        item.insert("is_primary".to_string(), AttributeValue::Bool(true));
    }
    item
}

/// A person's [`db::email_key`], backing the sparse `person` GSI `email_key-index` that
/// Tally sign-in looks members up by. Written alongside `email` and removed with it.
const EMAIL_KEY_ATTR: &str = "email_key";

const EMAIL_KEY_INDEX: &str = "email_key-index";

impl db::PersonStore for Handler {
    async fn get_persons<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Person>>> {
        self.get_records("person", ids).await
    }
    async fn get_person_id_by_registration_number(
        &self,
        registration_number: &str,
    ) -> db::Result<Vec<String>> {
        let resp = self
            .client
            .query()
            .table_name(self.table_name("person"))
            .index_name("registration_number-index")
            .key_condition_expression("registration_number = :registration_number")
            .expression_attribute_values(
                ":registration_number",
                AttributeValue::S(registration_number.to_string()),
            )
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "get_person_id_by_registration_number",
            resp.consumed_capacity(),
            CapKind::Read,
        );

        Ok(resp
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| Item(item).id())
            .collect::<HydrationResult<Vec<String>>>()?)
    }
    async fn get_person_ids_by_email(&self, email: &str) -> db::Result<Vec<String>> {
        let mut ids = Vec::new();
        let mut start_key = None;
        loop {
            let resp = self
                .client
                .query()
                .table_name(self.table_name("person"))
                .index_name(EMAIL_KEY_INDEX)
                .key_condition_expression("#k = :k")
                .expression_attribute_names("#k", EMAIL_KEY_ATTR)
                .expression_attribute_values(":k", AttributeValue::S(db::email_key(email)))
                .set_exclusive_start_key(start_key)
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "get_person_ids_by_email",
                resp.consumed_capacity(),
                CapKind::Read,
            );
            start_key = resp.last_evaluated_key;
            for item in resp.items.unwrap_or_default() {
                ids.push(Item(item).id()?);
            }
            if start_key.is_none() {
                return Ok(ids);
            }
        }
    }
    async fn get_person_id_by_ses_api_person_id(
        &self,
        ses_api_person_id: &str,
    ) -> db::Result<Vec<String>> {
        let resp = self
            .client
            .query()
            .table_name(self.table_name("person"))
            .index_name("ses_api_person_id-index")
            .key_condition_expression("ses_api_person_id = :ses_api_person_id")
            .expression_attribute_values(
                ":ses_api_person_id",
                AttributeValue::S(ses_api_person_id.to_string()),
            )
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "get_person_id_by_ses_api_person_id",
            resp.consumed_capacity(),
            CapKind::Read,
        );

        Ok(resp
            .items
            .unwrap_or_default()
            .into_iter()
            .map(|item| Item(item).id())
            .collect::<HydrationResult<Vec<String>>>()?)
    }
    async fn list_people_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> db::Result<Vec<Person>> {
        query_all("list_people_for_location", || {
            let query = self
                .client
                .query()
                .table_name(self.table_name("person"))
                .index_name("location_id-index")
                .key_condition_expression("location_id = :location_id")
                .expression_attribute_values(
                    ":location_id",
                    AttributeValue::S(location_id.to_string()),
                );

            if skip_deleted {
                query
                    .filter_expression("attribute_not_exists(deleted) OR deleted = :false")
                    .expression_attribute_values(":false", AttributeValue::N("0".to_string()))
            } else {
                query
            }
        })
        .await
    }
    async fn list_members_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> db::Result<Vec<Person>> {
        let mut members = self
            .list_people_for_location(location_id, skip_deleted)
            .await?;
        let mut seen: HashSet<String> = members.iter().map(|p| p.id.clone()).collect();

        // Find the secondary members through the sparse `person_unit` index. It is only a
        // way to find candidates: `secondary_location_ids` on the person decides, so a
        // stale row (directory sync writes the two separately) can't list someone.
        let rows: Vec<db::PersonUnit> = query_all("list_members_for_location", || {
            self.client
                .query()
                .table_name(self.table_name("person_unit"))
                .index_name("location_id-index")
                .key_condition_expression("location_id = :location_id")
                .expression_attribute_values(
                    ":location_id",
                    AttributeValue::S(location_id.to_string()),
                )
        })
        .await?;
        let mut candidates: Vec<&str> = Vec::new();
        for row in &rows {
            if row.membership_type.is_some() && seen.insert(row.person_id.clone()) {
                candidates.push(&row.person_id);
            }
        }
        for person in self.get_persons(&candidates).await?.into_iter().flatten() {
            if person.is_member_of(location_id) && !(skip_deleted && person.deleted.is_some()) {
                members.push(person);
            }
        }
        Ok(members)
    }
    async fn create_person(
        &self,
        location_id: &str,
        first_name: &str,
        last_name: &str,
        registration_number: &str,
    ) -> db::Result<Person> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let id = new_id();
        let now = crate::clock::now_sec();

        let resp = self
            .client
            .put_item()
            .table_name(self.table_name("person"))
            .item("id", AttributeValue::S(id.clone()))
            .item("location_id", AttributeValue::S(location_id.to_string()))
            .item("first_name", AttributeValue::S(first_name.to_string()))
            .item("last_name", AttributeValue::S(last_name.to_string()))
            .item(
                "registration_number",
                AttributeValue::S(registration_number.to_string()),
            )
            .item("deleted", AttributeValue::N("0".to_string()))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_person", resp.consumed_capacity(), CapKind::Write);

        Ok(Person {
            id,
            location_id: location_id.to_string(),
            first_name: first_name.to_string(),
            last_name: last_name.to_string(),
            registration_number: Some(registration_number.to_string()),
            ses_api_person_id: None,
            email: None,
            mobile: None,
            phones: None,
            preferred_name: None,
            badge_state: None,
            capability_tags: None,
            deleted: None,
            missing_since: None,
            signed_in_reminders_off_at: None,
            badge_emails_off_at: None,
            secondary_location_ids: vec![],
            created_at: Some(now),
            updated_at: Some(now),
        })
    }
    async fn update_person(&self, id: &str, change: db::PersonUpdateShape<'_>) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        match change {
            db::PersonUpdateShape::Fields {
                first_name,
                last_name,
                registration_number,
            } => {
                let resp = self.client.update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression("SET first_name = :first_name, last_name = :last_name, registration_number = :registration_number, updated_at = :updated_at")
                    .expression_attribute_values(":first_name", AttributeValue::S(first_name.to_string()))
                    .expression_attribute_values(":last_name", AttributeValue::S(last_name.to_string()))
                    .expression_attribute_values(":registration_number", AttributeValue::S(registration_number.to_string()))
                    .expression_attribute_values(":updated_at", AttributeValue::N(crate::clock::now_sec().to_string()))
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::Location { location_id } => {
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression("SET location_id = :location_id, updated_at = :updated_at")
                    .expression_attribute_values(
                        ":location_id",
                        AttributeValue::S(location_id.to_string()),
                    )
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::SesApiPersonId { ses_api_person_id } => {
                let mut request = self
                    .client
                    .update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );

                request = if let Some(v) = ses_api_person_id {
                    request
                        .update_expression(
                            "SET ses_api_person_id = :ses_api_person_id, updated_at = :updated_at",
                        )
                        .expression_attribute_values(
                            ":ses_api_person_id",
                            AttributeValue::S(v.to_string()),
                        )
                } else {
                    request
                        .update_expression("SET updated_at = :updated_at REMOVE ses_api_person_id")
                };

                let resp = request
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::Directory {
                email,
                mobile,
                phones,
                preferred_name,
                secondary_location_ids,
            } => {
                let s = |v: Option<&str>| v.map(|v| AttributeValue::S(v.to_string()));
                // `email_key` follows `email` (it backs `email_key-index`), and the contacts
                // feed serves `email`, so this restamps the contact key.
                let resp = set_or_remove(
                    self.client
                        .update_item()
                        .table_name(self.table_name("person"))
                        .key("id", AttributeValue::S(id.to_string()))
                        .condition_expression("attribute_exists(id)"),
                    vec![
                        ("email", s(email)),
                        (
                            EMAIL_KEY_ATTR,
                            email.map(|e| AttributeValue::S(db::email_key(e))),
                        ),
                        ("mobile", s(mobile)),
                        ("phones", s(phones)),
                        ("preferred_name", s(preferred_name)),
                        // A string set can't be stored empty, so none removes it.
                        (
                            "secondary_location_ids",
                            (!secondary_location_ids.is_empty())
                                .then(|| AttributeValue::Ss(secondary_location_ids.to_vec())),
                        ),
                    ],
                )
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::CapabilityTags { capability_tags } => {
                let resp = set_or_remove(
                    self.client
                        .update_item()
                        .table_name(self.table_name("person"))
                        .key("id", AttributeValue::S(id.to_string()))
                        .condition_expression("attribute_exists(id)"),
                    vec![(
                        "capability_tags",
                        capability_tags.map(|v| AttributeValue::S(v.to_string())),
                    )],
                )
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::MissingSince { missing_since } => {
                let mut request = self
                    .client
                    .update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );

                request = if let Some(v) = missing_since {
                    request
                        .update_expression(
                            "SET missing_since = :missing_since, updated_at = :updated_at",
                        )
                        .expression_attribute_values(
                            ":missing_since",
                            AttributeValue::N(v.to_string()),
                        )
                } else {
                    request.update_expression("SET updated_at = :updated_at REMOVE missing_since")
                };

                let resp = request
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::SignedInReminders { off_at }
            | db::PersonUpdateShape::BadgeEmails { off_at } => {
                let attribute = if matches!(change, db::PersonUpdateShape::SignedInReminders { .. })
                {
                    "signed_in_reminders_off_at"
                } else {
                    "badge_emails_off_at"
                };
                let resp = set_or_remove(
                    self.client
                        .update_item()
                        .table_name(self.table_name("person"))
                        .key("id", AttributeValue::S(id.to_string()))
                        .condition_expression("attribute_exists(id)"),
                    vec![(attribute, off_at.map(|v| AttributeValue::N(v.to_string())))],
                )
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::BadgeState {
                badge_state,
                expected,
            } => {
                let mut request = self
                    .client
                    .update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );

                request = match expected {
                    None => request.condition_expression(
                        "attribute_exists(id) AND attribute_not_exists(badge_state)",
                    ),
                    Some(expected) => request
                        .condition_expression("attribute_exists(id) AND badge_state = :expected")
                        .expression_attribute_values(
                            ":expected",
                            AttributeValue::S(expected.to_string()),
                        ),
                };

                request = match badge_state {
                    None => {
                        request.update_expression("SET updated_at = :updated_at REMOVE badge_state")
                    }
                    Some(badge_state) => request
                        .update_expression(
                            "SET badge_state = :badge_state, updated_at = :updated_at",
                        )
                        .expression_attribute_values(
                            ":badge_state",
                            AttributeValue::S(badge_state.to_string()),
                        ),
                };

                let resp = request
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| match e {
                        // The row is there but its badge state has moved on (a missing row
                        // fails the same condition, and is reported by the re-read).
                        SdkError::ServiceError(ref se)
                            if se.err().is_conditional_check_failed_exception() =>
                        {
                            db::Error::Conflict(format!("Person {} badge state changed", id))
                        }
                        e => db::Error::Infrastructure(sdk_err_msg(e)),
                    })?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::Undelete => {
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    // Drop any missing marker: it only ever applies to a live row.
                    .update_expression(
                        "SET deleted = :deleted, updated_at = :updated_at REMOVE missing_since",
                    )
                    .expression_attribute_values(":deleted", AttributeValue::N("0".to_string()))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
            db::PersonUpdateShape::Delete => {
                let deleted_time = crate::clock::now_sec().to_string();
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("person"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    // Drop any missing marker so it can never outlive the live row —
                    // roster reads skip deleted people and could never clear it later.
                    .update_expression(
                        "SET deleted = :deleted, updated_at = :updated_at REMOVE missing_since",
                    )
                    .expression_attribute_values(
                        ":deleted",
                        AttributeValue::N(deleted_time.clone()),
                    )
                    .expression_attribute_values(":updated_at", AttributeValue::N(deleted_time))
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
                record_capacity("update_person", resp.consumed_capacity(), CapKind::Write);
            }
        }

        Ok(())
    }
    async fn stamp_person_email_key(&self, id: &str, email: &str) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .update_item()
            .table_name(self.table_name("person"))
            .key("id", AttributeValue::S(id.to_string()))
            .condition_expression("email = :email")
            .update_expression(format!("SET {EMAIL_KEY_ATTR} = :email_key"))
            .expression_attribute_values(":email", AttributeValue::S(email.to_string()))
            .expression_attribute_values(":email_key", AttributeValue::S(db::email_key(email)))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| map_update_err(e, format!("Person {}", id)))?;
        record_capacity(
            "stamp_person_email_key",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn scan_persons(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Person>> {
        self.scan_page("scan_persons", "person", cursor, limit)
            .await
    }
    async fn scan_person_units(&self) -> db::Result<Vec<db::PersonUnit>> {
        scan_all("scan_person_units", || {
            self.client
                .scan()
                .table_name(self.table_name("person_unit"))
        })
        .await
    }
    async fn list_person_units(&self, person_id: &str) -> db::Result<Vec<db::PersonUnit>> {
        query_all("list_person_units", || {
            self.client
                .query()
                .table_name(self.table_name("person_unit"))
                .key_condition_expression("person_id = :person_id")
                .expression_attribute_values(":person_id", AttributeValue::S(person_id.to_string()))
                .consistent_read(true)
        })
        .await
    }
    async fn replace_person_units(
        &self,
        person_id: &str,
        units: &[db::PersonUnit],
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        if let Some(stray) = units.iter().find(|u| u.person_id != person_id) {
            return Err(db::Error::Infrastructure(format!(
                "replace_person_units for {person_id} was given a row for {}",
                stray.person_id
            )));
        }
        let table = self.table_name("person_unit");
        let current = self.list_person_units(person_id).await?;
        let now = crate::clock::now_sec();

        for old in &current {
            if units.iter().any(|u| u.entity_id == old.entity_id) {
                continue;
            }
            let resp = self
                .client
                .delete_item()
                .table_name(&table)
                .key("person_id", AttributeValue::S(person_id.to_string()))
                .key("entity_id", AttributeValue::S(old.entity_id.clone()))
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "replace_person_units",
                resp.consumed_capacity(),
                CapKind::Write,
            );
        }
        for unit in units {
            if current
                .iter()
                .any(|c| c.entity_id == unit.entity_id && c.same_content(unit))
            {
                continue;
            }
            let resp = self
                .client
                .put_item()
                .table_name(&table)
                .set_item(Some(person_unit_item(unit, now)))
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "replace_person_units",
                resp.consumed_capacity(),
                CapKind::Write,
            );
        }
        Ok(())
    }
}
