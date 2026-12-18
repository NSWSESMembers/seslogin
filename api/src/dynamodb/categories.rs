//! The `category` table: hydration and [`db::CategoryStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Category, Error, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{Handler, HydrationError, Item, record_capacity, scan_all, sdk_err_msg};

impl TryInto<Category> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<Category, Self::Error> {
        Ok(Category {
            id: self.id()?,
            name: self
                .string_field("name")?
                .unwrap_or(format!("Unnamed category {}", self.id()?)),
            enabled: self.bool_field("enabled")?.unwrap_or(false),
            is_virtual: self.bool_field("virtual")?.unwrap_or(false),
            nitc_participant_type: self.string_field("nitc_participant_type")?,
            nitc_group_id: self.string_field("nitc_group_id")?,
            group_name: self.string_field("group_name")?,
            short_name: self.string_field("short_name")?,
            icon: self.string_field("icon")?,
            created_at: self
                .i64_field("created_at")?
                .ok_or_else(|| anyhow!("Category missing created_at"))?
                as u64,
            updated_at: self
                .i64_field("updated_at")?
                .ok_or_else(|| anyhow!("Category missing updated_at"))?
                as u64,
        })
    }
}

impl db::CategoryStore for Handler {
    async fn list_categories(&self) -> db::Result<Vec<Category>> {
        // WARNING: using scan - use only in admin interface while table remains small
        scan_all("list_categories", || {
            self.client.scan().table_name(self.table_name("category"))
        })
        .await
    }
    async fn get_categories<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Category>>> {
        self.get_records("category", ids).await
    }
    async fn create_category(
        &self,
        id: Option<&str>,
        name: &str,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &db::CategoryDisplay,
    ) -> db::Result<Category> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let generated;
        let id = match id {
            Some(s) if !s.is_empty() => s,
            _ => {
                generated = new_id();
                &generated
            }
        };
        let now = crate::clock::now_sec();

        let mut put = self
            .client
            .put_item()
            .table_name(self.table_name("category"))
            .item("id", AttributeValue::S(id.to_string()))
            .item("name", AttributeValue::S(name.to_string()))
            .item("enabled", AttributeValue::Bool(true))
            .item("virtual", AttributeValue::Bool(is_virtual))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total);

        // Omit the optional NITC attributes when absent rather than storing
        // Null. nitc_group_id is the hash key of the nitc_group_id-index GSI,
        // where a Null value is rejected outright; for nitc_participant_type
        // omitting keeps the item clean and consistent.
        if let Some(gid) = nitc_group_id {
            put = put.item("nitc_group_id", AttributeValue::S(gid.to_string()));
        }
        if let Some(pt) = nitc_participant_type {
            put = put.item("nitc_participant_type", AttributeValue::S(pt.to_string()));
        }
        // Same for the display metadata: absent means the attribute is left off.
        if let Some(v) = &display.group_name {
            put = put.item("group_name", AttributeValue::S(v.clone()));
        }
        if let Some(v) = &display.short_name {
            put = put.item("short_name", AttributeValue::S(v.clone()));
        }
        if let Some(v) = &display.icon {
            put = put.item("icon", AttributeValue::S(v.clone()));
        }

        let resp = put
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_category", resp.consumed_capacity(), CapKind::Write);

        Ok(Category {
            id: id.to_string(),
            name: name.to_string(),
            enabled: true,
            is_virtual,
            nitc_participant_type: nitc_participant_type.map(str::to_string),
            nitc_group_id: nitc_group_id.map(str::to_string),
            group_name: display.group_name.clone(),
            short_name: display.short_name.clone(),
            icon: display.icon.clone(),
            created_at: now,
            updated_at: now,
        })
    }
    #[allow(clippy::too_many_arguments)]
    async fn update_category(
        &self,
        id: &str,
        name: &str,
        active: bool,
        is_virtual: bool,
        nitc_group_id: Option<&str>,
        nitc_participant_type: Option<&str>,
        display: &db::CategoryDisplay,
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        // Omit the optional NITC attributes when absent rather than storing
        // Null: SET them when present, otherwise REMOVE them. nitc_group_id is
        // the hash key of the nitc_group_id-index GSI, where a Null value is
        // rejected outright; nitc_participant_type is handled the same way for
        // consistency.
        let mut set_clauses = vec![
            "#name = :name",
            "enabled = :enabled",
            "#virtual = :virtual",
            "updated_at = :updated_at",
        ];
        let mut remove_clauses = Vec::new();
        let mut builder = self
            .client
            .update_item()
            .table_name(self.table_name("category"))
            .key("id", AttributeValue::S(id.to_string()))
            .expression_attribute_names("#name", "name")
            .expression_attribute_names("#virtual", "virtual")
            .expression_attribute_values(":name", AttributeValue::S(name.to_string()))
            .expression_attribute_values(":enabled", AttributeValue::Bool(active))
            .expression_attribute_values(":virtual", AttributeValue::Bool(is_virtual))
            .expression_attribute_values(
                ":updated_at",
                AttributeValue::N(crate::clock::now_sec().to_string()),
            );

        match nitc_group_id {
            Some(gid) => {
                set_clauses.push("nitc_group_id = :ngid");
                builder = builder
                    .expression_attribute_values(":ngid", AttributeValue::S(gid.to_string()));
            }
            None => remove_clauses.push("nitc_group_id"),
        }
        match nitc_participant_type {
            Some(pt) => {
                set_clauses.push("nitc_participant_type = :npt");
                builder =
                    builder.expression_attribute_values(":npt", AttributeValue::S(pt.to_string()));
            }
            None => remove_clauses.push("nitc_participant_type"),
        }
        // Display metadata: SET when present, REMOVE when cleared.
        for (attr, clause, placeholder, value) in [
            ("group_name", "group_name = :gn", ":gn", &display.group_name),
            ("short_name", "short_name = :sn", ":sn", &display.short_name),
            ("icon", "icon = :icon", ":icon", &display.icon),
        ] {
            match value {
                Some(v) => {
                    set_clauses.push(clause);
                    builder = builder
                        .expression_attribute_values(placeholder, AttributeValue::S(v.clone()));
                }
                None => remove_clauses.push(attr),
            }
        }

        let mut update_expr = format!("SET {}", set_clauses.join(", "));
        if !remove_clauses.is_empty() {
            update_expr.push_str(&format!(" REMOVE {}", remove_clauses.join(", ")));
        }

        let resp = builder
            .update_expression(update_expr)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("update_category", resp.consumed_capacity(), CapKind::Write);

        Ok(())
    }
}
