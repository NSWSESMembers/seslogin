//! The `test_pagination` table: hydration and [`db::TestPaginationStore`].

use std::collections::HashMap;

use anyhow::anyhow;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity};

use crate::db::{self, Error};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, Item, hydrate_items, page_scan_direction, record_capacity, sdk_err_msg,
};

impl TryInto<db::TestPaginationRow> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<db::TestPaginationRow, Self::Error> {
        Ok(db::TestPaginationRow {
            id: self.id()?,
            group_id: self
                .i64_field("group_id")?
                .ok_or_else(|| anyhow!("TestPaginationRow missing group_id"))?,
            number: self
                .i64_field("number")?
                .ok_or_else(|| anyhow!("TestPaginationRow missing number"))?,
            name: self
                .string_field("name")?
                .ok_or_else(|| anyhow!("TestPaginationRow missing name"))?,
            odd: self.i64_field("odd")?,
            even: self.string_field("even")?,
            mod5: self
                .i64_field("mod5")?
                .ok_or_else(|| anyhow!("TestPaginationRow missing mod5"))?,
        })
    }
}

impl db::TestPaginationStore for Handler {
    async fn list_test_pagination(
        &self,
        page: db::ListTestPaginationPage,
    ) -> db::Result<Vec<db::TestPaginationRow>> {
        let fetch_limit = page.limit as usize;
        let (scan_forward, reverse_output) =
            page_scan_direction(page.after.is_some(), page.before.is_some(), page.descending);

        let mut exclusive_start_key: Option<HashMap<String, AttributeValue>> =
            page.after.as_ref().or(page.before.as_ref()).map(|c| {
                HashMap::from([
                    ("id".to_string(), AttributeValue::S(c.id.clone())),
                    ("group_id".to_string(), AttributeValue::N("1".to_string())),
                    (
                        "number".to_string(),
                        AttributeValue::N(c.number.to_string()),
                    ),
                ])
            });

        let filter_expr: Option<&str> = page.filter.as_ref().map(|f| match f {
            db::TestPaginationFilter::OddOnly => "attribute_exists(odd)",
            db::TestPaginationFilter::EvenOnly => "attribute_exists(even)",
        });

        let mut rows: Vec<db::TestPaginationRow> = Vec::new();

        loop {
            let mut builder = self
                .client
                .query()
                .table_name(self.table_name("test_pagination"))
                .index_name("group_id-number-index")
                .key_condition_expression("group_id = :group_id")
                .expression_attribute_values(":group_id", AttributeValue::N("1".to_string()))
                .limit(page.limit)
                .scan_index_forward(scan_forward)
                .return_consumed_capacity(ReturnConsumedCapacity::Total);
            if let Some(expr) = filter_expr {
                builder = builder.filter_expression(expr);
            }
            if let Some(esk) = exclusive_start_key.take() {
                builder = builder.set_exclusive_start_key(Some(esk));
            }

            let resp = builder
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "list_test_pagination",
                resp.consumed_capacity(),
                CapKind::Read,
            );
            rows.extend(hydrate_items::<db::TestPaginationRow>(resp.items)?);
            exclusive_start_key = resp.last_evaluated_key;

            if rows.len() >= fetch_limit || exclusive_start_key.is_none() {
                break;
            }
        }

        if reverse_output {
            rows.reverse();
        }
        Ok(rows)
    }
}
