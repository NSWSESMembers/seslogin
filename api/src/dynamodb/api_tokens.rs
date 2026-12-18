//! The `api_token` table: hydration and [`db::ApiTokenStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, ApiToken, Error};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, Item, map_update_err, query_all, record_capacity, scan_all,
    sdk_err_msg,
};

impl TryInto<ApiToken> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<ApiToken, Self::Error> {
        Ok(ApiToken {
            id: self.id()?,
            name: self.string_field("name")?.unwrap_or_default(),
            token_hash: self
                .string_field("token_hash")?
                .ok_or_else(|| anyhow!("ApiToken missing token_hash"))?,
            location_grants: self.string_set_field("location_grants")?,
            read_only: self.bool_field("read_only")?.unwrap_or(false),
            created_at: self
                .i64_field("created_at")?
                .ok_or_else(|| anyhow!("ApiToken missing created_at"))?
                as u64,
            created_by_user_id: self.string_field("created_by_user_id")?.unwrap_or_default(),
            expires_at: self.i64_field("expires_at")?.map(|i| i as u64),
            revoked_at: self.i64_field("revoked_at")?.map(|i| i as u64),
            last_used_at: self.i64_field("last_used_at")?.map(|i| i as u64),
        })
    }
}

impl db::ApiTokenStore for Handler {
    async fn get_api_token(&self, id: &str) -> db::Result<Option<ApiToken>> {
        let resp = self
            .client
            .get_item()
            .table_name(self.table_name("api_token"))
            .key("id", AttributeValue::S(id.to_string()))
            .consistent_read(true)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("get_api_token", resp.consumed_capacity(), CapKind::Read);
        match resp.item {
            Some(item) => Ok(Some(Item(item).try_into()?)),
            None => Ok(None),
        }
    }
    async fn list_api_tokens(&self, filter: db::ListApiTokensFilter) -> db::Result<Vec<ApiToken>> {
        match filter {
            db::ListApiTokensFilter::ActiveOnly => {
                query_all("list_api_tokens", || {
                    self.client
                        .query()
                        .table_name(self.table_name("api_token"))
                        .index_name("active-index")
                        .key_condition_expression("active = :active")
                        .expression_attribute_values(":active", AttributeValue::N("1".to_string()))
                })
                .await
            }
            // Revoking a token REMOVEs `active`, which is the hash key of
            // `active-index`, so revoked rows are not in that index at all. A scan is
            // the only way to reach them. WARNING: using scan - fine while table
            // remains small.
            db::ListApiTokensFilter::All => {
                scan_all("list_api_tokens_all", || {
                    self.client.scan().table_name(self.table_name("api_token"))
                })
                .await
            }
        }
    }
    async fn create_api_token(
        &self,
        id: &str,
        name: &str,
        token_hash: &str,
        location_grants: Vec<String>,
        read_only: bool,
        expires_at: Option<u64>,
        created_by_user_id: &str,
    ) -> db::Result<ApiToken> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let unix_time = crate::clock::now_sec();

        let mut request = self
            .client
            .put_item()
            .table_name(self.table_name("api_token"))
            .item("id", AttributeValue::S(id.to_string()))
            .item("name", AttributeValue::S(name.to_string()))
            .item("token_hash", AttributeValue::S(token_hash.to_string()))
            .item("read_only", AttributeValue::Bool(read_only))
            .item("created_at", AttributeValue::N(unix_time.to_string()))
            .item(
                "created_by_user_id",
                AttributeValue::S(created_by_user_id.to_string()),
            )
            .item("active", AttributeValue::N("1".to_string()))
            // The id is caller-supplied now; never let a collision overwrite a token.
            .condition_expression("attribute_not_exists(id)");

        if !location_grants.is_empty() {
            request = request.item(
                "location_grants",
                AttributeValue::Ss(location_grants.clone()),
            );
        }
        if let Some(expires_at) = expires_at {
            request = request.item("expires_at", AttributeValue::N(expires_at.to_string()));
        }

        let resp = request
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_api_token", resp.consumed_capacity(), CapKind::Write);

        Ok(ApiToken {
            id: id.to_string(),
            name: name.to_string(),
            token_hash: token_hash.to_string(),
            location_grants,
            read_only,
            created_at: unix_time,
            created_by_user_id: created_by_user_id.to_string(),
            expires_at,
            revoked_at: None,
            last_used_at: None,
        })
    }
    async fn update_api_token(
        &self,
        id: &str,
        change: db::ApiTokenUpdateShape<'_>,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        match change {
            db::ApiTokenUpdateShape::Fields {
                name,
                location_grants,
                read_only,
                expires_at,
            } => {
                let mut update = self
                    .client
                    .update_item()
                    .table_name(self.table_name("api_token"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .expression_attribute_names("#name", "name")
                    .expression_attribute_values(":name", AttributeValue::S(name.to_string()))
                    .expression_attribute_values(":read_only", AttributeValue::Bool(read_only));

                let mut set_clauses = vec!["#name = :name", "read_only = :read_only"];
                let mut remove_clauses = vec![];

                if location_grants.is_empty() {
                    remove_clauses.push("location_grants");
                } else {
                    update = update.expression_attribute_values(
                        ":location_grants",
                        AttributeValue::Ss(location_grants),
                    );
                    set_clauses.push("location_grants = :location_grants");
                }

                if let Some(expires_at) = expires_at {
                    update = update.expression_attribute_values(
                        ":expires_at",
                        AttributeValue::N(expires_at.to_string()),
                    );
                    set_clauses.push("expires_at = :expires_at");
                } else {
                    remove_clauses.push("expires_at");
                }

                let mut expr = format!("SET {}", set_clauses.join(", "));
                if !remove_clauses.is_empty() {
                    expr.push_str(" REMOVE ");
                    expr.push_str(&remove_clauses.join(", "));
                }

                let resp = update
                    .update_expression(expr)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("ApiToken {}", id)))?;
                record_capacity("update_api_token", resp.consumed_capacity(), CapKind::Write);
            }
            db::ApiTokenUpdateShape::TouchLastUsed => {
                let unix_time = crate::clock::now_sec();
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("api_token"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression("SET last_used_at = :last_used_at")
                    .expression_attribute_values(
                        ":last_used_at",
                        AttributeValue::N(unix_time.to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("ApiToken {}", id)))?;
                record_capacity(
                    "touch_api_token_last_used",
                    resp.consumed_capacity(),
                    CapKind::Write,
                );
            }
            db::ApiTokenUpdateShape::Revoke => {
                let unix_time = crate::clock::now_sec();
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("api_token"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(id)")
                    .update_expression("SET revoked_at = :revoked_at REMOVE active")
                    .expression_attribute_values(
                        ":revoked_at",
                        AttributeValue::N(unix_time.to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("ApiToken {}", id)))?;
                record_capacity("revoke_api_token", resp.consumed_capacity(), CapKind::Write);
            }
        }
        Ok(())
    }
}
