//! The `location` table: hydration and [`db::LocationStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Error, Location, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{Handler, HydrationError, Item, record_capacity, scan_all, sdk_err_msg, set_or_remove};

impl TryInto<Location> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<Location, Self::Error> {
        let ses_api_headquarters_id = self
            .string_field("ses_api_headquarters_id")?
            .or_else(|| {
                self.i64_field("ses_api_headquarters_id")
                    .ok()
                    .flatten()
                    .map(|v| v.to_string())
            })
            .or_else(|| self.string_field("headquarters_id").ok().flatten())
            .or_else(|| {
                self.i64_field("headquarters_id")
                    .ok()
                    .flatten()
                    .map(|v| v.to_string())
            });

        Ok(Location {
            id: self.id()?,
            name: self
                .string_field("name")?
                .unwrap_or(format!("Unnamed location {}", self.id()?)),
            enabled: self.bool_field("enabled")?.unwrap_or(true),
            // `0` and absent both mean off.
            nitc_enabled: self
                .i64_field("nitc_enabled")?
                .map(|ts| ts as u64)
                .filter(|&ts| ts != 0),
            // Only stored when the location has opted out; absent means complete.
            nitc_complete_on_export: self.bool_field("nitc_complete_on_export")?.unwrap_or(true),
            gamification_enabled: self.bool_field("gamification_enabled")?.unwrap_or(false),
            badge_emails_enabled: self.bool_field("badge_emails_enabled")?.unwrap_or(false),
            sign_out_reminders_enabled: self
                .bool_field("sign_out_reminders_enabled")?
                .unwrap_or(false),
            ses_api_headquarters_id,
            last_successful_member_sync: self
                .i64_field("last_successful_member_sync")?
                .map(|i| i as u64),
            synced_members: self.i64_field("synced_members")?.map(|i| i as u64),
            ses_details: db::LocationSesDetails {
                code: self.string_field("code")?,
                latitude: self.f64_field("latitude")?,
                longitude: self.f64_field("longitude")?,
                zone_location_id: self.string_field("zone_location_id")?,
            },
            directory_details: db::LocationDirectoryDetails {
                entity_id: self.string_field("ses_directory_entity_id")?,
                address: self.address_field("address")?,
                postal_address: self.address_field("postal_address")?,
                email: self.string_field("email")?,
                phone: self.string_field("phone")?,
            },
            accreditations: self.string_field("accreditations")?,
            created_at: self
                .i64_field("created_at")?
                .ok_or_else(|| anyhow!("Location missing created_at"))?
                as u64,
            updated_at: self
                .i64_field("updated_at")?
                .ok_or_else(|| anyhow!("Location missing updated_at"))?
                as u64,
        })
    }
}

/// A [`db::LocationAddress`] as a map attribute, leaving out the parts it lacks.
fn address_value(address: &db::LocationAddress) -> AttributeValue {
    let parts = [
        ("line1", &address.line1),
        ("line2", &address.line2),
        ("suburb", &address.suburb),
        ("state", &address.state),
        ("postcode", &address.postcode),
        ("formatted", &address.formatted),
    ];
    AttributeValue::M(
        parts
            .into_iter()
            .filter_map(|(k, v)| v.clone().map(|v| (k.to_string(), AttributeValue::S(v))))
            .collect(),
    )
}

impl db::LocationStore for Handler {
    async fn create_location(
        &self,
        name: &str,
        nitc_enabled: Option<u64>,
        ses_api_headquarters_id: Option<&str>,
    ) -> db::Result<Location> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let id = new_id();
        let now = crate::clock::now_sec();

        let mut req = self
            .client
            .put_item()
            .table_name(self.table_name("location"))
            .item("id", AttributeValue::S(id.clone()))
            .item("name", AttributeValue::S(name.to_string()))
            .item("enabled", AttributeValue::Bool(true))
            .item(
                "nitc_enabled",
                AttributeValue::N(nitc_enabled.unwrap_or(0).to_string()),
            )
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total);

        if let Some(hq_id) = ses_api_headquarters_id {
            req = req.item(
                "ses_api_headquarters_id",
                AttributeValue::S(hq_id.to_string()),
            );
        }

        let resp = req
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_location", resp.consumed_capacity(), CapKind::Write);

        Ok(Location {
            id,
            name: name.to_string(),
            enabled: true,
            nitc_enabled,
            // Not stored on create — the attribute only appears if the location opts out.
            nitc_complete_on_export: true,
            // Likewise not stored on create — the attribute only appears if the location
            // opts in.
            gamification_enabled: false,
            badge_emails_enabled: false,
            sign_out_reminders_enabled: false,
            ses_api_headquarters_id: ses_api_headquarters_id.map(str::to_string),
            last_successful_member_sync: None,
            synced_members: None,
            ses_details: db::LocationSesDetails::default(),
            directory_details: db::LocationDirectoryDetails::default(),
            accreditations: None,
            created_at: now,
            updated_at: now,
        })
    }
    async fn get_locations<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Location>>> {
        self.get_records("location", ids).await
    }
    async fn list_locations(&self, filter: db::ListLocationsFilter) -> db::Result<Vec<Location>> {
        // WARNING: using scan - fine while table remains small
        scan_all("list_locations", || {
            let req = self.client.scan().table_name(self.table_name("location"));

            if let db::ListLocationsFilter::EnabledOnly = filter {
                req.filter_expression("enabled = :enabled")
                    .expression_attribute_values(":enabled", AttributeValue::Bool(true))
            } else {
                req
            }
        })
        .await
    }
    async fn update_location(
        &self,
        id: &str,
        change: db::LocationUpdateShape<'_>,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let base = self
            .client
            .update_item()
            .table_name(self.table_name("location"))
            .key("id", AttributeValue::S(id.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total);

        let req = match change {
            db::LocationUpdateShape::Fields {
                name,
                enabled,
                nitc_enabled,
                nitc_complete_on_export,
                gamification_enabled,
                badge_emails_enabled,
                sign_out_reminders_enabled,
            } => {
                let mut update_expr = String::from(
                    "SET #name = :name, enabled = :enabled, nitc_enabled = :nitc_enabled, updated_at = :updated_at",
                );
                // DynamoDB allows a single REMOVE section per expression, so every
                // attribute being cleared below is collected and appended once at the end.
                let mut remove_attrs: Vec<&str> = Vec::new();
                let mut req = base
                    .expression_attribute_names("#name", "name")
                    .expression_attribute_values(":name", AttributeValue::S(name.to_string()))
                    .expression_attribute_values(":enabled", AttributeValue::Bool(enabled))
                    .expression_attribute_values(
                        ":nitc_enabled",
                        AttributeValue::N(nitc_enabled.unwrap_or(0).to_string()),
                    )
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );

                // Completing on export is the default, so it is never stored: only the opt-out
                // is written, and choosing the default removes the attribute again. `None`
                // leaves whatever is there untouched.
                match nitc_complete_on_export {
                    Some(false) => {
                        update_expr
                            .push_str(", nitc_complete_on_export = :nitc_complete_on_export");
                        req = req.expression_attribute_values(
                            ":nitc_complete_on_export",
                            AttributeValue::Bool(false),
                        );
                    }
                    Some(true) => remove_attrs.push("nitc_complete_on_export"),
                    None => {}
                }

                // Gamification is off by default, so only the opt-in is written and
                // switching back off removes the attribute again. `None` leaves whatever
                // is there untouched.
                match gamification_enabled {
                    Some(true) => {
                        update_expr.push_str(", gamification_enabled = :gamification_enabled");
                        req = req.expression_attribute_values(
                            ":gamification_enabled",
                            AttributeValue::Bool(true),
                        );
                    }
                    Some(false) => remove_attrs.push("gamification_enabled"),
                    None => {}
                }

                // Badge emails likewise: off by default, only the opt-in is stored.
                match badge_emails_enabled {
                    Some(true) => {
                        update_expr.push_str(", badge_emails_enabled = :badge_emails_enabled");
                        req = req.expression_attribute_values(
                            ":badge_emails_enabled",
                            AttributeValue::Bool(true),
                        );
                    }
                    Some(false) => remove_attrs.push("badge_emails_enabled"),
                    None => {}
                }

                // And sign-out reminders.
                match sign_out_reminders_enabled {
                    Some(true) => {
                        update_expr
                            .push_str(", sign_out_reminders_enabled = :sign_out_reminders_enabled");
                        req = req.expression_attribute_values(
                            ":sign_out_reminders_enabled",
                            AttributeValue::Bool(true),
                        );
                    }
                    Some(false) => remove_attrs.push("sign_out_reminders_enabled"),
                    None => {}
                }

                if !remove_attrs.is_empty() {
                    update_expr.push_str(" REMOVE ");
                    update_expr.push_str(&remove_attrs.join(", "));
                }

                req.update_expression(update_expr)
            }
            db::LocationUpdateShape::LastSyncTime {
                time,
                synced_members,
            } => base
                .update_expression(
                    "SET last_successful_member_sync = :last_successful_member_sync, \
                     synced_members = :synced_members",
                )
                .expression_attribute_values(
                    ":synced_members",
                    AttributeValue::N(synced_members.to_string()),
                )
                .expression_attribute_values(
                    ":last_successful_member_sync",
                    AttributeValue::N(time.to_string()),
                ),
            db::LocationUpdateShape::Name { name } => base
                .update_expression("SET #name = :name, updated_at = :updated_at")
                .expression_attribute_names("#name", "name")
                .expression_attribute_values(":name", AttributeValue::S(name.to_string()))
                .expression_attribute_values(
                    ":updated_at",
                    AttributeValue::N(crate::clock::now_sec().to_string()),
                ),
            db::LocationUpdateShape::SesDetails { details, directory } => {
                let mut values = vec![
                    ("code", details.code.clone().map(AttributeValue::S)),
                    (
                        "latitude",
                        details.latitude.map(|v| AttributeValue::N(v.to_string())),
                    ),
                    (
                        "longitude",
                        details.longitude.map(|v| AttributeValue::N(v.to_string())),
                    ),
                    (
                        "zone_location_id",
                        details.zone_location_id.clone().map(AttributeValue::S),
                    ),
                ];
                if let Some(directory) = directory {
                    values.extend([
                        (
                            "ses_directory_entity_id",
                            directory.entity_id.clone().map(AttributeValue::S),
                        ),
                        ("address", directory.address.as_ref().map(address_value)),
                        (
                            "postal_address",
                            directory.postal_address.as_ref().map(address_value),
                        ),
                        ("email", directory.email.clone().map(AttributeValue::S)),
                        ("phone", directory.phone.clone().map(AttributeValue::S)),
                    ]);
                }
                set_or_remove(base, values)
            }
            db::LocationUpdateShape::Accreditations { accreditations } => set_or_remove(
                base,
                vec![(
                    "accreditations",
                    accreditations.map(|v| AttributeValue::S(v.to_string())),
                )],
            ),
        };

        let resp = req
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("update_location", resp.consumed_capacity(), CapKind::Write);

        Ok(())
    }
}
