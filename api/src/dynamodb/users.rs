//! The `user` table: hydration and [`db::UserStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Error, User, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, HydrationResult, Item, map_update_err, record_capacity, scan_all,
    sdk_err_msg,
};

impl TryInto<User> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<User, Self::Error> {
        Ok(User {
            id: self.id()?,
            email: self
                .string_field("email")?
                .ok_or_else(|| anyhow!("User missing email"))?,
            is_super: self.bool_field("super")?.unwrap_or(false),
            is_dev: self.bool_field("dev")?.unwrap_or(false),
            disaggregate_virtual_periods: self
                .bool_field("disaggregate_virtual_periods")?
                .unwrap_or(false),
            location_grants: self.string_set_field("location_grants")?,
            location_read_only_grants: self.string_set_field("location_read_only_grants")?,
            enabled: self.i64_field("enabled")?.is_some(),
            access_time: self.i64_field("access_time")?.map(|i| i as u64),
            email_config: {
                let raw = self.string_field("email_config")?;
                match raw {
                    None => serde_json::Map::new(),
                    Some(s) if s.trim().is_empty() => serde_json::Map::new(),
                    Some(s) => serde_json::from_str(&s)
                        .map_err(|e| anyhow!("Invalid email_config JSON: {}", e))?,
                }
            },
            created_at: self
                .i64_field("created_at")?
                .ok_or_else(|| anyhow!("User missing created_at"))? as u64,
            updated_at: self
                .i64_field("updated_at")?
                .ok_or_else(|| anyhow!("User missing updated_at"))? as u64,
        })
    }
}

impl db::UserStore for Handler {
    async fn get_users<T: AsRef<str> + Sync>(&self, ids: &[T]) -> db::Result<Vec<Option<User>>> {
        self.get_records("user", ids).await
    }
    async fn get_user_id_by_email(&self, email: &str) -> db::Result<Vec<String>> {
        let resp = self
            .client
            .query()
            .table_name(self.table_name("user"))
            .index_name("email-index")
            .key_condition_expression("email = :email")
            .expression_attribute_values(":email", AttributeValue::S(email.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "get_user_id_by_email",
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
    async fn list_users(&self) -> db::Result<Vec<User>> {
        // WARNING: using scan - fine while table remains small
        scan_all("list_users", || {
            // Strongly consistent so the duplicate email check sees a user created a
            // moment ago.
            self.client
                .scan()
                .table_name(self.table_name("user"))
                .consistent_read(true)
        })
        .await
    }
    async fn create_user(
        &self,
        email: &str,
        is_super: bool,
        location_grants: Vec<String>,
        location_read_only_grants: Vec<String>,
    ) -> db::Result<User> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let id = new_id();
        let now = crate::clock::now_sec();

        let mut put = self
            .client
            .put_item()
            .table_name(self.table_name("user"))
            .item("id", AttributeValue::S(id.clone()))
            .item("email", AttributeValue::S(email.to_string()))
            .item("super", AttributeValue::Bool(is_super))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .item("enabled", AttributeValue::N("1".to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total);

        // A String Set can't be empty, so omit the attribute entirely when there
        // are no grants rather than storing Null (see the omit-over-Null note in
        // CLAUDE.md).
        if !location_grants.is_empty() {
            put = put.item(
                "location_grants",
                AttributeValue::Ss(location_grants.clone()),
            );
        }
        if !location_read_only_grants.is_empty() {
            put = put.item(
                "location_read_only_grants",
                AttributeValue::Ss(location_read_only_grants.clone()),
            );
        }

        let resp = put
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_user", resp.consumed_capacity(), CapKind::Write);

        Ok(User {
            id,
            email: email.to_string(),
            is_super,
            is_dev: false,
            location_grants,
            location_read_only_grants,
            enabled: true,
            access_time: None,
            email_config: serde_json::Map::new(),
            disaggregate_virtual_periods: false,
            created_at: now,
            updated_at: now,
        })
    }
    async fn update_user(&self, id: &str, change: db::UserUpdateShape<'_>) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        match change {
            db::UserUpdateShape::Fields {
                email,
                is_super,
                is_dev,
                enabled,
                location_grants,
                location_read_only_grants,
            } => {
                let mut set_clauses = vec![
                    "email = :email",
                    "#super = :super",
                    "dev = :dev",
                    "updated_at = :updated_at",
                ];
                let mut remove_clauses = Vec::new();
                let mut builder = self
                    .client
                    .update_item()
                    .table_name(self.table_name("user"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .expression_attribute_names("#super", "super")
                    .expression_attribute_values(":email", AttributeValue::S(email.to_string()))
                    .expression_attribute_values(":super", AttributeValue::Bool(is_super))
                    .expression_attribute_values(":dev", AttributeValue::Bool(is_dev))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );

                // A String Set can't be empty, so omit/REMOVE the attribute when
                // there are no grants rather than storing Null (see the
                // omit-over-Null note in CLAUDE.md).
                if location_grants.is_empty() {
                    remove_clauses.push("location_grants");
                } else {
                    set_clauses.push("location_grants = :location_grants");
                    builder = builder.expression_attribute_values(
                        ":location_grants",
                        AttributeValue::Ss(location_grants),
                    );
                }

                // Same omit-over-Null rule; `None` means leave the attribute alone.
                match location_read_only_grants {
                    None => {}
                    Some(grants) if grants.is_empty() => {
                        remove_clauses.push("location_read_only_grants");
                    }
                    Some(grants) => {
                        set_clauses.push("location_read_only_grants = :location_read_only_grants");
                        builder = builder.expression_attribute_values(
                            ":location_read_only_grants",
                            AttributeValue::Ss(grants),
                        );
                    }
                }

                // `enabled` is stored sparsely: N:1 when enabled, attribute removed
                // when disabled (so it can back a sparse GSI later).
                if enabled {
                    set_clauses.push("enabled = :enabled");
                    builder = builder.expression_attribute_values(
                        ":enabled",
                        AttributeValue::N("1".to_string()),
                    );
                } else {
                    remove_clauses.push("enabled");
                }

                let mut update_expr = format!("SET {}", set_clauses.join(", "));
                if !remove_clauses.is_empty() {
                    update_expr.push_str(&format!(" REMOVE {}", remove_clauses.join(", ")));
                }
                builder = builder.update_expression(update_expr);

                let resp = builder
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("User {}", id)))?;
                record_capacity("update_user", resp.consumed_capacity(), CapKind::Write);
            }
            db::UserUpdateShape::AccessTime => {
                let unix_time = crate::clock::now_sec();
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("user"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .update_expression("SET access_time = :access_time")
                    .expression_attribute_values(
                        ":access_time",
                        AttributeValue::N(unix_time.to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
                record_capacity("update_user", resp.consumed_capacity(), CapKind::Write);
            }
            db::UserUpdateShape::EmailConfig { email_config } => {
                let serialized = serde_json::to_string(&email_config)
                    .map_err(|e| Error::Infrastructure(format!("email_config serialize: {e}")))?;
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("user"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression("SET email_config = :cfg, updated_at = :updated_at")
                    .expression_attribute_values(":cfg", AttributeValue::S(serialized))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("User {}", id)))?;
                record_capacity("update_user", resp.consumed_capacity(), CapKind::Write);
            }
            db::UserUpdateShape::DisaggregateVirtualPeriods { value } => {
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("user"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression(
                        "SET disaggregate_virtual_periods = :v, updated_at = :updated_at",
                    )
                    .expression_attribute_values(":v", AttributeValue::Bool(value))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("User {}", id)))?;
                record_capacity("update_user", resp.consumed_capacity(), CapKind::Write);
            }
        }
        Ok(())
    }
}
