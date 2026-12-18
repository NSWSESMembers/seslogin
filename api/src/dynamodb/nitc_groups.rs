//! The `nitc_group` and `nitc_tag` tables: hydration and [`db::NitcGroupStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Error, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{Handler, HydrationError, Item, record_capacity, scan_all, sdk_err_msg};

impl TryInto<db::NitcGroup> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<db::NitcGroup, Self::Error> {
        let nitc_tag_ids = self
            .string_set_field("nitc_tag_ids")?
            .iter()
            .map(|s| {
                s.parse::<i32>()
                    .map_err(|e| anyhow!("Invalid nitc_tag_id: {}", e))
            })
            .collect::<anyhow::Result<Vec<i32>>>()?;
        Ok(db::NitcGroup {
            id: self.id()?,
            nitc_type: self.string_field("nitc_type")?.unwrap_or_default(),
            nitc_tag_ids,
            created_at: self.i64_field("created_at")?.map(|i| i as u64),
            updated_at: self.i64_field("updated_at")?.map(|i| i as u64),
        })
    }
}

impl TryInto<db::NitcTag> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<db::NitcTag, Self::Error> {
        let id = self
            .id()?
            .parse::<i32>()
            .map_err(|e| anyhow!("Invalid nitc_tag id: {}", e))?;
        Ok(db::NitcTag {
            id,
            name: self.string_field("name")?.unwrap_or_default(),
            primary_activity_name: self
                .string_field("primary_activity_name")?
                .unwrap_or_default(),
        })
    }
}

impl db::NitcGroupStore for Handler {
    async fn get_nitc_group(&self, id: &str) -> db::Result<Option<db::NitcGroup>> {
        let resp = self
            .client
            .get_item()
            .table_name(self.table_name("nitc_group"))
            .key("id", AttributeValue::S(id.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("get_nitc_group", resp.consumed_capacity(), CapKind::Read);
        resp.item
            .map(|i| Item(i).try_into())
            .transpose()
            .map_err(db::Error::from)
    }
    async fn get_nitc_groups<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::NitcGroup>>> {
        self.get_records("nitc_group", ids).await
    }
    async fn list_nitc_groups(&self) -> db::Result<Vec<db::NitcGroup>> {
        scan_all("list_nitc_groups", || {
            self.client.scan().table_name(self.table_name("nitc_group"))
        })
        .await
    }
    async fn create_nitc_group(
        &self,
        id: Option<&str>,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> db::Result<db::NitcGroup> {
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
            .table_name(self.table_name("nitc_group"))
            .item("id", AttributeValue::S(id.to_string()))
            .item("nitc_type", AttributeValue::S(nitc_type.to_string()))
            .item("created_at", AttributeValue::N(now.to_string()))
            .item("updated_at", AttributeValue::N(now.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total);

        // A String Set can't be empty, so omit the attribute entirely when there
        // are no tags rather than storing Null (see the omit-over-Null note in
        // CLAUDE.md).
        if !nitc_tag_ids.is_empty() {
            put = put.item(
                "nitc_tag_ids",
                AttributeValue::Ss(nitc_tag_ids.iter().map(|i| i.to_string()).collect()),
            );
        }

        let resp = put
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "create_nitc_group",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(db::NitcGroup {
            id: id.to_string(),
            nitc_type: nitc_type.to_string(),
            nitc_tag_ids: nitc_tag_ids.to_vec(),
            created_at: Some(now),
            updated_at: Some(now),
        })
    }
    async fn update_nitc_group(
        &self,
        id: &str,
        nitc_type: &str,
        nitc_tag_ids: &[i32],
    ) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        // A String Set can't be empty, so SET the attribute when there are tags,
        // otherwise REMOVE it rather than storing Null (see the omit-over-Null
        // note in CLAUDE.md).
        let mut update_expr = String::from("SET nitc_type = :type, updated_at = :updated_at");
        let mut builder = self
            .client
            .update_item()
            .table_name(self.table_name("nitc_group"))
            .key("id", AttributeValue::S(id.to_string()))
            .expression_attribute_values(":type", AttributeValue::S(nitc_type.to_string()))
            .expression_attribute_values(
                ":updated_at",
                AttributeValue::N(crate::clock::now_sec().to_string()),
            );

        if nitc_tag_ids.is_empty() {
            update_expr.push_str(" REMOVE nitc_tag_ids");
        } else {
            update_expr.push_str(", nitc_tag_ids = :tags");
            builder = builder.expression_attribute_values(
                ":tags",
                AttributeValue::Ss(nitc_tag_ids.iter().map(|i| i.to_string()).collect()),
            );
        }

        let resp = builder
            .update_expression(update_expr)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "update_nitc_group",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn delete_nitc_group(&self, id: &str) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .delete_item()
            .table_name(self.table_name("nitc_group"))
            .key("id", AttributeValue::S(id.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "delete_nitc_group",
            resp.consumed_capacity(),
            CapKind::Write,
        );
        Ok(())
    }
    async fn list_nitc_tags(&self) -> db::Result<Vec<db::NitcTag>> {
        scan_all("list_nitc_tags", || {
            self.client.scan().table_name(self.table_name("nitc_tag"))
        })
        .await
    }
    async fn put_nitc_tag(&self, tag: &db::NitcTag) -> db::Result<()> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let resp = self
            .client
            .put_item()
            .table_name(self.table_name("nitc_tag"))
            .item("id", AttributeValue::S(tag.id.to_string()))
            .item("name", AttributeValue::S(tag.name.clone()))
            .item(
                "primary_activity_name",
                AttributeValue::S(tag.primary_activity_name.clone()),
            )
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("put_nitc_tag", resp.consumed_capacity(), CapKind::Write);
        Ok(())
    }
}
