//! The `login_code` table: hydration and [`db::LoginCodeStore`].

use anyhow::anyhow;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::operation::put_item::PutItemError;
use aws_sdk_dynamodb::operation::update_item::UpdateItemError;
use aws_sdk_dynamodb::types::{
    AttributeValue, ReturnConsumedCapacity, ReturnValue, ReturnValuesOnConditionCheckFailure,
};

use crate::db::{self, Error, LoginCode, LoginCodeAttempt, LoginCodePut};

use super::{CapKind, Handler, HydrationError, Item, record_capacity, sdk_err_msg};

impl TryInto<LoginCode> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<LoginCode, Self::Error> {
        Ok(LoginCode {
            email: self
                .string_field("email")?
                .ok_or_else(|| anyhow!("LoginCode missing email"))?,
            code_hash: self
                .string_field("code_hash")?
                .ok_or_else(|| anyhow!("LoginCode missing code_hash"))?,
            expires_at: self
                .i64_field("expires_at")?
                .ok_or_else(|| anyhow!("LoginCode missing expires_at"))?
                as u64,
            attempts: self.i64_field("attempts")?.unwrap_or(0) as u64,
            last_sent_at: self
                .i64_field("last_sent_at")?
                .ok_or_else(|| anyhow!("LoginCode missing last_sent_at"))?
                as u64,
        })
    }
}

impl db::LoginCodeStore for Handler {
    async fn put_login_code(
        &self,
        email: &str,
        code_hash: &str,
        expires_at: u64,
        now: u64,
        min_interval: u64,
    ) -> db::Result<LoginCodePut> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let result = self
            .client
            .put_item()
            .table_name(self.table_name("login_code"))
            .item("email", AttributeValue::S(email.to_string()))
            .item("code_hash", AttributeValue::S(code_hash.to_string()))
            .item("expires_at", AttributeValue::N(expires_at.to_string()))
            .item("attempts", AttributeValue::N("0".to_string()))
            .item("last_sent_at", AttributeValue::N(now.to_string()))
            .condition_expression("attribute_not_exists(last_sent_at) OR last_sent_at <= :cutoff")
            .expression_attribute_values(
                ":cutoff",
                AttributeValue::N(now.saturating_sub(min_interval).to_string()),
            )
            .return_values(ReturnValue::AllOld)
            .return_values_on_condition_check_failure(ReturnValuesOnConditionCheckFailure::AllOld)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await;
        match result {
            Ok(resp) => {
                record_capacity("put_login_code", resp.consumed_capacity(), CapKind::Write);
                // The new code is stored either way, so an unreadable old one is no error.
                let replaced = resp.attributes.and_then(|old| Item(old).try_into().ok());
                Ok(LoginCodePut::Stored { replaced })
            }
            Err(SdkError::ServiceError(ref se))
                if let PutItemError::ConditionalCheckFailedException(failed) = se.err() =>
            {
                let item = failed.item().ok_or_else(|| {
                    Error::Infrastructure("put_login_code refused without the current code".into())
                })?;
                Ok(LoginCodePut::TooSoon(Item(item.clone()).try_into()?))
            }
            Err(e) => Err(Error::Infrastructure(sdk_err_msg(e))),
        }
    }

    async fn count_login_code_attempt(
        &self,
        email: &str,
        now: u64,
        max_attempts: u64,
    ) -> db::Result<LoginCodeAttempt> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let result = self
            .client
            .update_item()
            .table_name(self.table_name("login_code"))
            .key("email", AttributeValue::S(email.to_string()))
            .update_expression("ADD attempts :one")
            // False when there is no row, so this never creates one.
            .condition_expression("expires_at > :now AND attempts < :max")
            .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
            .expression_attribute_values(":now", AttributeValue::N(now.to_string()))
            .expression_attribute_values(":max", AttributeValue::N(max_attempts.to_string()))
            .return_values(ReturnValue::AllNew)
            .return_values_on_condition_check_failure(ReturnValuesOnConditionCheckFailure::AllOld)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await;
        match result {
            Ok(resp) => {
                record_capacity(
                    "count_login_code_attempt",
                    resp.consumed_capacity(),
                    CapKind::Write,
                );
                let item = resp.attributes.ok_or_else(|| {
                    Error::Infrastructure("count_login_code_attempt returned no code".into())
                })?;
                Ok(LoginCodeAttempt::Counted(Item(item).try_into()?))
            }
            Err(SdkError::ServiceError(ref se))
                if let UpdateItemError::ConditionalCheckFailedException(failed) = se.err() =>
            {
                let Some(item) = failed.item() else {
                    return Ok(LoginCodeAttempt::NoCode);
                };
                let code: LoginCode = Item(item.clone()).try_into()?;
                Ok(if now >= code.expires_at {
                    LoginCodeAttempt::Expired(code)
                } else {
                    LoginCodeAttempt::TooManyAttempts
                })
            }
            Err(e) => Err(Error::Infrastructure(sdk_err_msg(e))),
        }
    }

    async fn take_login_code(&self, email: &str, code_hash: &str) -> db::Result<bool> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let result = self
            .client
            .delete_item()
            .table_name(self.table_name("login_code"))
            .key("email", AttributeValue::S(email.to_string()))
            .condition_expression("code_hash = :hash")
            .expression_attribute_values(":hash", AttributeValue::S(code_hash.to_string()))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await;
        match result {
            Ok(resp) => {
                record_capacity("take_login_code", resp.consumed_capacity(), CapKind::Write);
                Ok(true)
            }
            Err(SdkError::ServiceError(se)) if se.err().is_conditional_check_failed_exception() => {
                Ok(false)
            }
            Err(e) => Err(Error::Infrastructure(sdk_err_msg(e))),
        }
    }
}
