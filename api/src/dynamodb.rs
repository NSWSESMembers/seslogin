use crate::db::{self, HasID};
use crate::db::{Error, UserToken};
use crate::request_metrics::{DdbCallKind as CapKind, METRICS};
use anyhow::anyhow;
use aws_config::meta::region::RegionProviderChain;
use aws_sdk_dynamodb::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_dynamodb::operation::query::builders::QueryFluentBuilder;
use aws_sdk_dynamodb::operation::scan::builders::ScanFluentBuilder;
use aws_sdk_dynamodb::operation::update_item::UpdateItemError;
use aws_sdk_dynamodb::operation::update_item::builders::UpdateItemFluentBuilder;
use aws_sdk_dynamodb::types::{ConsumedCapacity, KeysAndAttributes, ReturnConsumedCapacity};
use aws_sdk_dynamodb::{Client, types::AttributeValue};
use std::collections::HashMap;

mod ephemeral_state;
mod kiosk_keys;

mod login_codes;
mod oauth_grants;
mod passkeys;

mod api_tokens;
mod audit_log;
mod categories;
mod locations;
mod nitc_events;
mod nitc_groups;
mod people;
mod periods;
mod sessions;
mod trophies;
mod user_tokens;
mod users;

/// Extract the most useful info from a DynamoDB SdkError.
/// `{}` just prints "service error"; `{:?}` dumps raw HTTP responses.
/// This gives the DynamoDB error code + message for service errors, or the
/// variant name for infrastructure errors (dispatch failure, timeout, etc.).
fn sdk_err_msg<E: ProvideErrorMetadata>(e: SdkError<E>) -> String {
    match (e.code(), e.message()) {
        (Some(code), Some(msg)) => format!("{code}: {msg}"),
        (Some(code), None) => code.to_string(),
        (None, Some(msg)) => msg.to_string(),
        (None, None) => format!("{e}"),
    }
}

fn is_conditional_check_failed(e: &SdkError<UpdateItemError>) -> bool {
    matches!(e, SdkError::ServiceError(se) if se.err().is_conditional_check_failed_exception())
}

fn map_update_err(e: SdkError<UpdateItemError>, not_found_msg: String) -> db::Error {
    if let SdkError::ServiceError(ref se) = e
        && se.err().is_conditional_check_failed_exception()
    {
        return db::Error::NotFound(not_found_msg);
    }
    db::Error::Infrastructure(sdk_err_msg(e))
}

/// Map a failed `TransactWriteItems` to [`db::Error::NotFound`] when one of its
/// conditions failed, as [`map_update_err`] does for a single update.
fn map_transact_err(
    e: SdkError<aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError>,
    not_found_msg: String,
) -> db::Error {
    if let SdkError::ServiceError(ref se) = e
        && let aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError::TransactionCanceledException(tce) = se.err()
        && tce
            .cancellation_reasons()
            .iter()
            .any(|r| r.code() == Some("ConditionalCheckFailed"))
    {
        return db::Error::NotFound(not_found_msg);
    }
    db::Error::Infrastructure(sdk_err_msg(e))
}

/// Pull the post-update `v` (version) attribute out of an `UpdateItemOutput`
/// built with `.return_values(ReturnValue::UpdatedNew)`. Shared by every
/// `update_period` shape and `end_period`, all of which `ADD v :one`.
fn parse_new_version(
    resp: &aws_sdk_dynamodb::operation::update_item::UpdateItemOutput,
) -> db::Result<u64> {
    resp.attributes
        .as_ref()
        .and_then(|a| a.get("v"))
        .and_then(|v| v.as_n().ok())
        .and_then(|n| n.parse::<u64>().ok())
        .ok_or_else(|| Error::Infrastructure("Missing version in update response".to_string()))
}

/// Generate a new unique ID for DB entities; see [`db::new_id`].
pub use crate::db::new_id;

#[derive(Clone, Debug, PartialEq)]
pub struct Item(HashMap<String, AttributeValue>);

impl Item {
    /// The item's primary key.
    ///
    /// A row with no `id`, or an `id` that is not a string, is corrupt rather than
    /// merely unexpected — but it is still just one bad row, so this reports a
    /// hydration error and leaves the rest of the table readable. It used to panic,
    /// which took down the whole process (in Lambda, the whole invocation) over a
    /// single item.
    pub fn id(&self) -> HydrationResult<String> {
        let value = self
            .0
            .get("id")
            .ok_or_else(|| anyhow!("Encountered an item with a missing id field"))?;
        let id = value
            .as_s()
            .map_err(|_| anyhow!("Encountered an item with an ID that is not a string"))?;
        Ok(id.to_string())
    }

    /// True if the attribute is present at all, regardless of type. Used for
    /// presence-marker attributes like `active` that encode state by existence.
    pub fn has_field(&self, field: &str) -> bool {
        self.0.contains_key(field)
    }

    pub fn string_field(&self, field: &str) -> anyhow::Result<Option<String>> {
        if let Some(v) = self.0.get(field) {
            match v {
                AttributeValue::S(s) => Ok(Some(s.to_owned())),
                AttributeValue::Null(_) => Ok(None),
                _ => Err(anyhow!("Item had string field of wrong type: {}", field)),
            }
        } else {
            Ok(None)
        }
    }

    pub fn i64_field(&self, field: &str) -> anyhow::Result<Option<i64>> {
        if let Some(v) = self.0.get(field) {
            if let Ok(n) = v.as_n() {
                if let Ok(n) = n.parse::<i64>() {
                    Ok(Some(n))
                } else {
                    Err(anyhow!("Item had unparseable number field: {}", field))
                }
            } else {
                Err(anyhow!("Item had number field of wrong type: {}", field))
            }
        } else {
            Ok(None)
        }
    }

    pub fn f64_field(&self, field: &str) -> anyhow::Result<Option<f64>> {
        match self.0.get(field) {
            None | Some(AttributeValue::Null(_)) => Ok(None),
            Some(AttributeValue::N(n)) => n
                .parse::<f64>()
                .map(Some)
                .map_err(|_| anyhow!("Item had unparseable number field: {}", field)),
            Some(_) => Err(anyhow!("Item had number field of wrong type: {}", field)),
        }
    }

    /// A map attribute of optional string parts, as a [`db::LocationAddress`].
    pub fn address_field(&self, field: &str) -> anyhow::Result<Option<db::LocationAddress>> {
        let map = match self.0.get(field) {
            None | Some(AttributeValue::Null(_)) => return Ok(None),
            Some(AttributeValue::M(map)) => map,
            Some(_) => return Err(anyhow!("Item had map field of wrong type: {}", field)),
        };
        let part = |name: &str| match map.get(name) {
            None | Some(AttributeValue::Null(_)) => Ok(None),
            Some(AttributeValue::S(s)) => Ok(Some(s.clone())),
            Some(_) => Err(anyhow!("Item had {}.{} of wrong type", field, name)),
        };
        Ok(Some(db::LocationAddress {
            line1: part("line1")?,
            line2: part("line2")?,
            suburb: part("suburb")?,
            state: part("state")?,
            postcode: part("postcode")?,
            formatted: part("formatted")?,
        }))
    }

    pub fn bool_field(&self, field: &str) -> anyhow::Result<Option<bool>> {
        if let Some(v) = self.0.get(field) {
            if let Ok(b) = v.as_bool() {
                Ok(Some(*b))
            } else {
                Err(anyhow!("Item had bool field of wrong type: {}", field))
            }
        } else {
            Ok(None)
        }
    }

    /// Get a string set field, erroring if it is of the wrong type
    /// if it is missing, returns an empty Vec
    pub fn string_set_field(&self, field: &str) -> anyhow::Result<Vec<String>> {
        if let Some(v) = self.0.get(field) {
            if let Ok(ss) = v.as_ss() {
                Ok(ss.to_owned())
            } else if v.as_null().is_ok() {
                Ok(vec![]) // null means empty set
            } else {
                Err(anyhow!(
                    "Item had string set/null field of wrong type: {}",
                    field
                ))
            }
        } else {
            Ok(vec![]) // missing field means empty set
        }
    }

    /// Get an ordered list of strings (an `L` of `S`), erroring if it or any element is
    /// of the wrong type. Missing or null is an empty Vec.
    pub fn string_list_field(&self, field: &str) -> anyhow::Result<Vec<String>> {
        match self.0.get(field) {
            None => Ok(vec![]),
            Some(v) if v.as_null().is_ok() => Ok(vec![]),
            Some(v) => v
                .as_l()
                .map_err(|_| anyhow!("Item had list field of wrong type: {}", field))?
                .iter()
                .map(|e| {
                    e.as_s()
                        .cloned()
                        .map_err(|_| anyhow!("Item had list field with a non-string: {}", field))
                })
                .collect(),
        }
    }
}

/// A row that could not be turned into its typed record.
///
/// Carries the offending row's `id` where one could be read, because the whole point of
/// the error is to send someone to look at that row. Without it a failed listing says
/// only which table was being read — which, for a table with tens of thousands of rows,
/// is not an actionable report.
#[derive(Debug)]
pub struct HydrationError {
    source: anyhow::Error,
    record_id: Option<String>,
}

impl HydrationError {
    /// Attach the row's `id`, if it is not already known.
    ///
    /// An inner conversion may already have identified a more specific record, so an
    /// existing id is never overwritten.
    fn with_record_id(mut self, record_id: Option<String>) -> Self {
        if self.record_id.is_none() {
            self.record_id = record_id;
        }
        self
    }

    /// The offending row's `id`, where it was readable. `None` means the row's own `id`
    /// attribute is what is broken.
    pub fn record_id(&self) -> Option<&str> {
        self.record_id.as_deref()
    }
}

impl std::fmt::Display for HydrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.record_id {
            Some(id) => write!(f, "record {id}: {}", self.source),
            None => write!(f, "{}", self.source),
        }
    }
}

impl std::error::Error for HydrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// Lets the `TryInto` impls keep using `?` on `anyhow` errors. The id is filled in
/// afterwards by [`hydrate_item`], which is the only place that still has the raw row.
impl From<anyhow::Error> for HydrationError {
    fn from(source: anyhow::Error) -> Self {
        Self {
            source,
            record_id: None,
        }
    }
}

type HydrationResult<T> = Result<T, HydrationError>;

/// automatically convert errors in TryInto to db::Error::Hydration
impl From<HydrationError> for db::Error {
    fn from(value: HydrationError) -> Self {
        db::Error::Hydration(value.to_string())
    }
}

/// A condition that a session row is still at `version`, as hydrated: a row written
/// before sessions were versioned has no `v` and hydrates as 0. With the `:v` value to
/// bind, when the condition needs one.
fn version_condition(version: u64) -> (&'static str, Option<AttributeValue>) {
    if version == 0 {
        ("attribute_not_exists(v)", None)
    } else {
        ("v = :v", Some(AttributeValue::N(version.to_string())))
    }
}

/// The new session version from an `update_item` that ran `ADD v :one` with
/// `ReturnValues::UpdatedNew`.
fn returned_version(attributes: Option<&HashMap<String, AttributeValue>>) -> db::Result<u64> {
    attributes
        .and_then(|a| a.get("v"))
        .and_then(|v| v.as_n().ok())
        .and_then(|n| n.parse::<u64>().ok())
        .ok_or_else(|| {
            Error::Infrastructure("Missing version in session update response".to_string())
        })
}

/// The session attributes backing [`crate::client_info::ClientInfo`], paired with the
/// value to write. `None` means the client didn't report that field, so it is removed
/// from the item rather than stored as Null.
///
/// This is the single source of truth for the attribute names on the write side; the
/// `TryInto<Session>` impl above reads the same names, and
/// `client_info_round_trips_through_dynamodb_attributes` holds the two together.
fn client_info_attributes(
    info: &crate::client_info::ClientInfo,
) -> [(&'static str, Option<AttributeValue>); 12] {
    let s = |value: &Option<String>| value.clone().map(AttributeValue::S);
    let n = |value: &Option<i64>| value.map(|v| AttributeValue::N(v.to_string()));
    let u = |value: &Option<u64>| value.map(|v| AttributeValue::N(v.to_string()));
    [
        ("client_env", s(&info.env)),
        ("client_origin", s(&info.origin)),
        ("client_api_url", s(&info.api_url)),
        ("client_profile", s(&info.profile)),
        ("client_user_agent", s(&info.user_agent)),
        ("client_screen", s(&info.screen)),
        ("client_display_mode", s(&info.display_mode)),
        ("client_timezone", s(&info.timezone)),
        ("client_clock_skew_secs", n(&info.clock_skew_secs)),
        ("client_uptime_secs", u(&info.uptime_secs)),
        ("client_pending_version", s(&info.pending_version)),
        ("client_contact_failures", u(&info.contact_failures)),
    ]
}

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

/// Finish an `update_item` that `SET`s each attribute with a value and `REMOVE`s each one
/// without, stamping `updated_at`. Attribute names go through placeholders, since some of
/// them (`code`, `name`) are reserved words.
fn set_or_remove(
    mut req: UpdateItemFluentBuilder,
    values: Vec<(&str, Option<AttributeValue>)>,
) -> UpdateItemFluentBuilder {
    let mut sets = vec!["updated_at = :updated_at".to_string()];
    let mut removes = Vec::new();
    for (i, (name, value)) in values.into_iter().enumerate() {
        let placeholder = format!("#a{i}");
        req = req.expression_attribute_names(&placeholder, name);
        match value {
            Some(value) => {
                sets.push(format!("{placeholder} = :v{i}"));
                req = req.expression_attribute_values(format!(":v{i}"), value);
            }
            None => removes.push(placeholder),
        }
    }
    let mut expr = format!("SET {}", sets.join(", "));
    if !removes.is_empty() {
        expr.push_str(" REMOVE ");
        expr.push_str(&removes.join(", "));
    }
    req.update_expression(expr).expression_attribute_values(
        ":updated_at",
        AttributeValue::N(crate::clock::now_sec().to_string()),
    )
}

#[derive(Debug)]
pub struct Handler {
    table_prefix: String,
    client: Client,
    read_only: bool,
}

impl Handler {
    fn table_name(&self, name: &str) -> String {
        format!("{}_{}", self.table_prefix, name)
    }

    /// The `trophy` rows in a unit's partition whose `sk` starts with `prefix`, in `sk`
    /// order (reversed if `descending`), stopping once there are `limit` of them.
    async fn query_trophy_rows(
        &self,
        location_id: &str,
        prefix: &str,
        descending: bool,
        limit: Option<usize>,
    ) -> db::Result<Vec<HashMap<String, AttributeValue>>> {
        let mut rows = Vec::new();
        let mut exclusive_start_key = None;
        loop {
            let mut query = self
                .client
                .query()
                .table_name(self.table_name("trophy"))
                .key_condition_expression("location_id = :l AND begins_with(sk, :p)")
                .expression_attribute_values(":l", AttributeValue::S(location_id.to_string()))
                .expression_attribute_values(":p", AttributeValue::S(prefix.to_string()))
                .scan_index_forward(!descending)
                .set_exclusive_start_key(exclusive_start_key.take())
                .return_consumed_capacity(ReturnConsumedCapacity::Total);
            if let Some(limit) = limit {
                query = query.limit(i32::try_from(limit - rows.len()).unwrap_or(i32::MAX));
            }
            let resp = query
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity("query_trophy_rows", resp.consumed_capacity(), CapKind::Read);
            rows.extend(resp.items.unwrap_or_default());
            exclusive_start_key = resp.last_evaluated_key;
            if exclusive_start_key.is_none() || limit.is_some_and(|limit| rows.len() >= limit) {
                return Ok(rows);
            }
        }
    }

    /// Remove the `public_key` attribute from every session row that still has one: the
    /// backfill for plans/kiosk-key-binding.md step 4.3b, after which sessions keep only
    /// `key_fingerprint` and the key's public half is on its `kiosk_key` row. Returns
    /// how many rows had one, and how many of those it cleared: none in a read-only
    /// (dry-run) handler, which only counts.
    ///
    /// Each removal is conditional on the attribute still being there, so a row a key
    /// write cleared in the meantime is skipped. Not audited: the audit log shows a
    /// session's key only as present or not, read from `key_fingerprint`, which this
    /// leaves alone, so no entry would show a change.
    pub async fn remove_session_public_keys(&self) -> db::Result<(usize, usize)> {
        let table = self.table_name("session");
        let mut found = 0;
        let mut removed = 0;
        let mut exclusive_start_key = None;
        loop {
            let resp = self
                .client
                .scan()
                .table_name(&table)
                .projection_expression("id")
                .filter_expression("attribute_exists(public_key)")
                .set_exclusive_start_key(exclusive_start_key.take())
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
            record_capacity(
                "remove_session_public_keys",
                resp.consumed_capacity(),
                CapKind::Read,
            );
            for item in resp.items.unwrap_or_default() {
                let id = Item(item).id()?;
                found += 1;
                if self.read_only {
                    continue;
                }
                match self
                    .client
                    .update_item()
                    .table_name(&table)
                    .key("id", AttributeValue::S(id.clone()))
                    .condition_expression("attribute_exists(public_key)")
                    .update_expression("REMOVE public_key")
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                {
                    Ok(resp) => {
                        record_capacity(
                            "remove_session_public_keys",
                            resp.consumed_capacity(),
                            CapKind::Write,
                        );
                        removed += 1;
                    }
                    Err(e) => match map_update_err(e, format!("session {id}")) {
                        Error::NotFound(_) => {}
                        other => return Err(other),
                    },
                }
            }
            exclusive_start_key = resp.last_evaluated_key;
            if exclusive_start_key.is_none() {
                return Ok((found, removed));
            }
        }
    }

    pub async fn new(table_prefix: &str, read_only: bool) -> Self {
        let region_provider = RegionProviderChain::default_provider().or_else("ap-southeast-2");
        let config = crate::aws_config_loader()
            .region(region_provider)
            .load()
            .await;
        let client = Client::new(&config);
        Self {
            client,
            table_prefix: table_prefix.to_string(),
            read_only,
        }
    }

    /// One page of a base-table scan, hydrated leniently so a corrupt row is reported
    /// rather than failing the page. See [`db::ScanPage`] for why an empty page does
    /// not mean the walk is over.
    async fn scan_page<R>(
        &self,
        op: &'static str,
        name: &str,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<R>>
    where
        Item: TryInto<R, Error = HydrationError>,
    {
        let mut builder = self
            .client
            .scan()
            .table_name(self.table_name(name))
            .limit(limit)
            .return_consumed_capacity(ReturnConsumedCapacity::Total);
        if let Some(cursor) = cursor {
            builder = builder.set_exclusive_start_key(Some(HashMap::from([(
                "id".to_string(),
                AttributeValue::S(cursor.last_id),
            )])));
        }

        let resp = builder
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(op, resp.consumed_capacity(), CapKind::Read);

        Ok(db::ScanPage {
            rows: hydrate_items_lenient(resp.items)
                .into_iter()
                .map(|row| row.map_err(db::Error::from))
                .collect(),
            next: scan_cursor_from_key(resp.last_evaluated_key),
        })
    }

    async fn get_records<R, T>(&self, name: &str, ids: &[T]) -> db::Result<Vec<Option<R>>>
    where
        T: AsRef<str> + Sync,
        R: HasID + 'static,
        Item: TryInto<R, Error = HydrationError>,
    {
        let ids = ids.iter().map(|id| id.as_ref()).collect::<Vec<&str>>();
        let mut results: HashMap<String, R> = HashMap::new();

        for chunk in ids.chunks(100) {
            let keys = chunk
                .iter()
                .map(|id| HashMap::from([("id".to_string(), AttributeValue::S(id.to_string()))]))
                .collect();
            for item in self.batch_get_items(name, keys).await? {
                let rec: R = hydrate_item(item)?;
                results.insert(rec.id().to_string(), rec);
            }
        }

        Ok(ids
            .clone()
            .into_iter()
            .map(|id| results.remove(id))
            .collect())
    }

    /// `BatchGetItem` for up to 100 primary keys of one table, in no particular order;
    /// a key with no row simply yields nothing.
    ///
    /// DynamoDB is allowed to return fewer items than requested — under throttling or
    /// when a response would exceed 16MB it defers the rest into `UnprocessedKeys`.
    /// Those keys must be re-requested, or the caller sees a row that exists as if it
    /// were missing.
    async fn batch_get_items(
        &self,
        name: &str,
        keys: Vec<HashMap<String, AttributeValue>>,
    ) -> db::Result<Vec<HashMap<String, AttributeValue>>> {
        let table_name = self.table_name(name);
        let mut pending = keys;
        let mut items = Vec::new();

        for attempt in 1..=BATCH_GET_MAX_ATTEMPTS {
            if attempt > 1 {
                tokio::time::sleep(batch_get_backoff(attempt - 1)).await;
            }

            let resp = self
                .client
                .batch_get_item()
                .request_items(
                    table_name.clone(),
                    KeysAndAttributes::builder()
                        .set_keys(Some(pending.clone()))
                        .build()
                        .map_err(|e| Error::Infrastructure(e.to_string()))?,
                )
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .send()
                .await
                .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;

            batch_record_capacity(
                &format!("batch_get {name}"),
                resp.consumed_capacity(),
                CapKind::Read,
            );
            if let Some(mut responses) = resp.responses
                && let Some(found) = responses.remove(&table_name)
            {
                items.extend(found);
            }

            pending = unprocessed_keys_for(&table_name, resp.unprocessed_keys);
            if pending.is_empty() {
                return Ok(items);
            }
            tracing::warn!(
                table = %table_name,
                unprocessed = pending.len(),
                attempt,
                "batch_get returned unprocessed keys; retrying"
            );
        }

        // Returning nothing for these would be indistinguishable from the rows not
        // existing, so fail loudly instead.
        Err(Error::Infrastructure(format!(
            "batch_get {table_name}: {} key(s) still unprocessed after {BATCH_GET_MAX_ATTEMPTS} attempts",
            pending.len(),
        )))
    }
}

/// Read a scan's continuation key back into a cursor.
///
/// A base-table scan's `LastEvaluatedKey` is just the primary key, and every scannable
/// table is hash-keyed on a string `id`. A key of any other shape means the assumption
/// no longer holds, so treat it as the end of the walk rather than guessing.
fn scan_cursor_from_key(key: Option<HashMap<String, AttributeValue>>) -> Option<db::ScanCursor> {
    key?.get("id")
        .and_then(|v| v.as_s().ok())
        .map(|id| db::ScanCursor {
            last_id: id.to_string(),
        })
}

/// How many times a single `BatchGetItem` chunk is sent before giving up. Four retries
/// after the first attempt, which at the backoff below spans roughly 750ms — long enough
/// to ride out an ordinary throttle, short enough not to stall a request.
const BATCH_GET_MAX_ATTEMPTS: usize = 5;

/// Delay before retry number `retry` (1-based): 50ms doubling to a 1s ceiling.
fn batch_get_backoff(retry: usize) -> std::time::Duration {
    let ms = 50u64
        .saturating_mul(1u64 << retry.min(8).saturating_sub(1))
        .min(1000);
    std::time::Duration::from_millis(ms)
}

/// The keys DynamoDB deferred for our table, if any.
///
/// `UnprocessedKeys` is keyed by table name and is absent — not empty — when everything
/// was processed, so both shapes have to mean "nothing left to do".
fn unprocessed_keys_for(
    table_name: &str,
    unprocessed: Option<HashMap<String, KeysAndAttributes>>,
) -> Vec<HashMap<String, AttributeValue>> {
    unprocessed
        .and_then(|mut tables| tables.remove(table_name))
        .map(|ka| ka.keys)
        .unwrap_or_default()
}

fn record_capacity(desc: &str, cap: Option<&ConsumedCapacity>, kind: CapKind) {
    let rcu = cap.and_then(|c| c.read_capacity_units());
    let wcu = cap.and_then(|c| c.write_capacity_units());
    let (rcu, wcu) = if rcu.is_some() || wcu.is_some() {
        (rcu.unwrap_or(0.0), wcu.unwrap_or(0.0))
    } else {
        let total = cap.and_then(|c| c.capacity_units()).unwrap_or(0.0);
        match kind {
            CapKind::Read => (total, 0.0),
            CapKind::Write => (0.0, total),
        }
    };
    let _ = METRICS.try_with(|m| m.record(desc, kind, rcu, wcu));
}

fn batch_record_capacity(desc: &str, caps: &[ConsumedCapacity], kind: CapKind) {
    let rcu_sum: f64 = caps.iter().filter_map(|c| c.read_capacity_units()).sum();
    let wcu_sum: f64 = caps.iter().filter_map(|c| c.write_capacity_units()).sum();
    let (rcu, wcu) = if rcu_sum > 0.0 || wcu_sum > 0.0 {
        (rcu_sum, wcu_sum)
    } else {
        let total: f64 = caps.iter().filter_map(|c| c.capacity_units()).sum();
        match kind {
            CapKind::Read => (total, 0.0),
            CapKind::Write => (0.0, total),
        }
    };
    let _ = METRICS.try_with(|m| m.record(desc, kind, rcu, wcu));
}

/// Returns `(scan_forward, reverse_output)` for a DynamoDB cursor-paginated GSI query.
///
/// `scan_forward` is passed to `.scan_index_forward()`.
/// `reverse_output` is true when the caller asked for backward pagination via a
/// `before` cursor without a competing `after` cursor — the collected rows must be
/// reversed before returning so the caller always sees them in natural index order.
fn page_scan_direction(has_after: bool, has_before: bool, descending: bool) -> (bool, bool) {
    let scan_forward = match (has_after, has_before) {
        (true, _) => !descending,
        (false, true) => descending,
        (false, false) => !descending,
    };
    (scan_forward, has_before && !has_after)
}

fn hydrate_item<T>(raw: HashMap<String, AttributeValue>) -> HydrationResult<T>
where
    Item: TryInto<T, Error = HydrationError>,
{
    let item = Item(raw);
    let record_id = item.id().ok();
    item.try_into().map_err(|e| e.with_record_id(record_id))
}

/// Hydrate a page of rows, stopping at the first bad one.
///
/// This is the default because production read paths should fail loudly rather than
/// quietly serve a short list. Tools that need to survey every bad row in one pass want
/// [`hydrate_items_lenient`] instead.
fn hydrate_items<T>(items: Option<Vec<HashMap<String, AttributeValue>>>) -> HydrationResult<Vec<T>>
where
    Item: TryInto<T, Error = HydrationError>,
{
    items
        .unwrap_or_default()
        .into_iter()
        .map(hydrate_item)
        .collect()
}

/// Hydrate a page of rows, reporting each row's outcome independently.
///
/// One corrupt row hides every row after it under [`hydrate_items`], so a consistency
/// check built on that would need one pass per bad row to enumerate them all. Here the
/// caller sees every failure at once, each already tagged with its record id.
fn hydrate_items_lenient<T>(
    items: Option<Vec<HashMap<String, AttributeValue>>>,
) -> Vec<HydrationResult<T>>
where
    Item: TryInto<T, Error = HydrationError>,
{
    items
        .unwrap_or_default()
        .into_iter()
        .map(hydrate_item)
        .collect()
}

/// Run a query to exhaustion, following DynamoDB's 1MB-per-page continuation key.
///
/// `build` is invoked once per page because the SDK's fluent builders are not `Clone`;
/// it must produce an identically-configured request every time. `ExclusiveStartKey` and
/// `ReturnConsumedCapacity` are applied by this helper, and capacity is recorded per page
/// so the metrics reflect the real cost of the full walk.
///
/// The loop breaks only when DynamoDB reports no continuation key. With a
/// `FilterExpression` a page can come back with zero items and still have more to read,
/// so breaking on an empty item list would silently truncate.
async fn query_all_items(
    op: &'static str,
    build: impl Fn() -> QueryFluentBuilder,
) -> db::Result<Vec<HashMap<String, AttributeValue>>> {
    let mut items: Vec<HashMap<String, AttributeValue>> = Vec::new();
    let mut exclusive_start_key: Option<HashMap<String, AttributeValue>> = None;

    loop {
        let mut builder = build().return_consumed_capacity(ReturnConsumedCapacity::Total);
        if let Some(esk) = exclusive_start_key.take() {
            builder = builder.set_exclusive_start_key(Some(esk));
        }

        let resp = builder
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(op, resp.consumed_capacity(), CapKind::Read);

        items.extend(resp.items.unwrap_or_default());
        exclusive_start_key = resp.last_evaluated_key;
        if exclusive_start_key.is_none() {
            return Ok(items);
        }
    }
}

/// `query_all_items`, hydrated into typed records.
async fn query_all<T>(
    op: &'static str,
    build: impl Fn() -> QueryFluentBuilder,
) -> db::Result<Vec<T>>
where
    Item: TryInto<T, Error = HydrationError>,
{
    Ok(hydrate_items(Some(query_all_items(op, build).await?))?)
}

/// Scan equivalent of [`query_all_items`]. Same 1MB paging rules apply.
async fn scan_all_items(
    op: &'static str,
    build: impl Fn() -> ScanFluentBuilder,
) -> db::Result<Vec<HashMap<String, AttributeValue>>> {
    let mut items: Vec<HashMap<String, AttributeValue>> = Vec::new();
    let mut exclusive_start_key: Option<HashMap<String, AttributeValue>> = None;

    loop {
        let mut builder = build().return_consumed_capacity(ReturnConsumedCapacity::Total);
        if let Some(esk) = exclusive_start_key.take() {
            builder = builder.set_exclusive_start_key(Some(esk));
        }

        let resp = builder
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(op, resp.consumed_capacity(), CapKind::Read);

        items.extend(resp.items.unwrap_or_default());
        exclusive_start_key = resp.last_evaluated_key;
        if exclusive_start_key.is_none() {
            return Ok(items);
        }
    }
}

/// `scan_all_items`, hydrated into typed records.
async fn scan_all<T>(op: &'static str, build: impl Fn() -> ScanFluentBuilder) -> db::Result<Vec<T>>
where
    Item: TryInto<T, Error = HydrationError>,
{
    Ok(hydrate_items(Some(scan_all_items(op, build).await?))?)
}

impl db::Handler for Handler {
    async fn scan_user_tokens(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<UserToken>> {
        self.scan_page("scan_user_tokens", "user_token", cursor, limit)
            .await
    }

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

#[cfg(test)]
mod tests {
    use super::nitc_events::{nitc_event_key, topic_date_key};
    use super::trophies::{trophy_holder_item, trophy_notice_item, trophy_reign_item};
    use super::{
        Item, batch_get_backoff, client_info_attributes, hydrate_items, hydrate_items_lenient,
        scan_cursor_from_key, unprocessed_keys_for,
    };
    use crate::db;
    use crate::db::Category;
    use aws_sdk_dynamodb::types::{AttributeValue, KeysAndAttributes};
    use chrono::NaiveDate;
    use std::collections::HashMap;

    fn raw(fields: &[(&str, AttributeValue)]) -> HashMap<String, AttributeValue> {
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn item(fields: &[(&str, AttributeValue)]) -> Item {
        Item(raw(fields))
    }

    /// A category row that hydrates cleanly.
    fn good_category(id: &str) -> HashMap<String, AttributeValue> {
        raw(&[
            ("id", AttributeValue::S(id.to_string())),
            ("name", AttributeValue::S("Training".to_string())),
            ("created_at", AttributeValue::N("1000".to_string())),
            ("updated_at", AttributeValue::N("2000".to_string())),
        ])
    }

    /// Same, but missing `updated_at` — bad in a way that has nothing to do with the id,
    /// so the id is still readable and must appear in the error.
    fn bad_category(id: &str) -> HashMap<String, AttributeValue> {
        raw(&[
            ("id", AttributeValue::S(id.to_string())),
            ("name", AttributeValue::S("Training".to_string())),
            ("created_at", AttributeValue::N("1000".to_string())),
        ])
    }

    #[test]
    fn id_reads_a_string_key() {
        let row = item(&[("id", AttributeValue::S("abc123".to_string()))]);
        assert_eq!(row.id().unwrap(), "abc123");
    }

    #[test]
    fn id_of_a_row_without_one_is_an_error_not_a_panic() {
        let row = item(&[("name", AttributeValue::S("orphan".to_string()))]);
        let err = row.id().expect_err("a row with no id must not hydrate");
        assert!(
            err.to_string().contains("missing id"),
            "unhelpful message: {err}"
        );
    }

    #[test]
    fn id_of_the_wrong_type_is_an_error_not_a_panic() {
        // Every id in this schema is a string; a numeric one means something wrote the
        // row outside the normal paths.
        let row = item(&[("id", AttributeValue::N("42".to_string()))]);
        let err = row.id().expect_err("a non-string id must not hydrate");
        assert!(
            err.to_string().contains("not a string"),
            "unhelpful message: {err}"
        );
    }

    fn passkey_row(owner: &[(&str, &str)]) -> Item {
        let mut fields = vec![
            ("id", AttributeValue::S("cred1".to_string())),
            ("name", AttributeValue::S("Phone".to_string())),
            ("passkey_json", AttributeValue::S("{}".to_string())),
            ("created_at", AttributeValue::N("1000".to_string())),
        ];
        for (k, v) in owner {
            fields.push((k, AttributeValue::S(v.to_string())));
        }
        item(&fields)
    }

    #[test]
    fn a_passkey_belongs_to_whichever_owner_attribute_it_has() {
        let user: db::WebauthnCredential = passkey_row(&[("user_id", "u1")]).try_into().unwrap();
        assert_eq!(user.owner, db::PasskeyOwner::User("u1".into()));
        let member: db::WebauthnCredential =
            passkey_row(&[("person_id", "p1")]).try_into().unwrap();
        assert_eq!(member.owner, db::PasskeyOwner::Member("p1".into()));
    }

    #[test]
    fn a_passkey_with_both_owners_or_neither_does_not_hydrate() {
        for owner in [&[("user_id", "u1"), ("person_id", "p1")][..], &[]] {
            let hydrated: Result<db::WebauthnCredential, _> = passkey_row(owner).try_into();
            assert!(hydrated.is_err(), "{owner:?}");
        }
    }

    #[test]
    fn hydrating_a_row_with_no_id_fails_the_row_rather_than_the_process() {
        // The point of the whole change: one corrupt row is a failed conversion, so a
        // caller can report it and carry on reading the rest of the table.
        let row = item(&[
            ("name", AttributeValue::S("Training".to_string())),
            ("created_at", AttributeValue::N("1000".to_string())),
            ("updated_at", AttributeValue::N("2000".to_string())),
        ]);
        let hydrated: Result<Category, _> = row.try_into();
        assert!(hydrated.is_err());
    }

    #[test]
    fn hydration_failure_names_the_offending_record() {
        let items = vec![good_category("cat1"), bad_category("cat2")];
        let err = hydrate_items::<Category>(Some(items))
            .expect_err("a row missing updated_at must not hydrate");
        assert_eq!(err.record_id(), Some("cat2"));
        // The id belongs in the message too — most callers only ever see the string,
        // via db::Error::Hydration.
        let msg = err.to_string();
        assert!(msg.contains("cat2"), "id missing from message: {msg}");
        assert!(msg.contains("updated_at"), "cause missing: {msg}");
    }

    #[test]
    fn hydration_failure_on_the_id_itself_reports_no_record() {
        // Nothing to name here: the id is what's broken. The message must still say so
        // rather than claiming some other record is at fault.
        let items = vec![raw(&[("name", AttributeValue::S("orphan".to_string()))])];
        let err = hydrate_items::<Category>(Some(items)).expect_err("no id, no hydration");
        assert_eq!(err.record_id(), None);
        assert!(
            err.to_string().contains("missing id"),
            "unhelpful message: {err}"
        );
    }

    #[test]
    fn strict_hydration_stops_at_the_first_bad_row() {
        let items = vec![good_category("cat1"), bad_category("cat2")];
        assert!(hydrate_items::<Category>(Some(items)).is_err());
    }

    #[test]
    fn lenient_hydration_reports_every_row_independently() {
        // The reason the lenient variant exists: under the strict helper, cat4 is
        // invisible until cat2 is fixed, so surveying a table takes one pass per bad row.
        let items = vec![
            good_category("cat1"),
            bad_category("cat2"),
            bad_category("cat3"),
            good_category("cat4"),
        ];
        let results = hydrate_items_lenient::<Category>(Some(items));

        assert_eq!(results.len(), 4);
        assert_eq!(results[0].as_ref().unwrap().id, "cat1");
        assert_eq!(results[3].as_ref().unwrap().id, "cat4");

        let failed: Vec<&str> = results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .filter_map(|e| e.record_id())
            .collect();
        assert_eq!(failed, vec!["cat2", "cat3"]);
    }

    #[test]
    fn hydrating_nothing_yields_nothing() {
        assert!(hydrate_items::<Category>(None).unwrap().is_empty());
        assert!(hydrate_items_lenient::<Category>(None).is_empty());
    }

    fn key(id: &str) -> HashMap<String, AttributeValue> {
        HashMap::from([("id".to_string(), AttributeValue::S(id.to_string()))])
    }

    #[test]
    fn a_scan_with_no_continuation_key_is_finished() {
        assert_eq!(scan_cursor_from_key(None), None);
    }

    #[test]
    fn scan_cursor_round_trips_the_primary_key() {
        let key = HashMap::from([("id".to_string(), AttributeValue::S("p42".to_string()))]);
        assert_eq!(
            scan_cursor_from_key(Some(key)),
            Some(db::ScanCursor {
                last_id: "p42".to_string()
            })
        );
    }

    #[test]
    fn an_unexpected_continuation_key_shape_ends_the_walk() {
        // A base-table scan's key is just the string `id`. Anything else means the
        // assumption behind ScanCursor no longer holds, and stopping is safer than
        // guessing a resume point and silently skipping rows.
        let numeric = HashMap::from([("id".to_string(), AttributeValue::N("42".to_string()))]);
        assert_eq!(scan_cursor_from_key(Some(numeric)), None);

        let wrong_attr =
            HashMap::from([("email".to_string(), AttributeValue::S("a@b.c".to_string()))]);
        assert_eq!(scan_cursor_from_key(Some(wrong_attr)), None);
    }

    #[test]
    fn no_unprocessed_keys_means_nothing_left_to_do() {
        // DynamoDB omits the field entirely when everything was processed, but an empty
        // map is also legal. Both must read as "done", or the retry loop never ends.
        assert!(unprocessed_keys_for("seslogin_person", None).is_empty());
        assert!(unprocessed_keys_for("seslogin_person", Some(HashMap::new())).is_empty());
    }

    #[test]
    fn unprocessed_keys_are_read_for_our_table_only() {
        let deferred = KeysAndAttributes::builder()
            .set_keys(Some(vec![key("p1"), key("p2")]))
            .build()
            .unwrap();
        let other = KeysAndAttributes::builder()
            .set_keys(Some(vec![key("s1")]))
            .build()
            .unwrap();
        let unprocessed = HashMap::from([
            ("seslogin_person".to_string(), deferred),
            ("seslogin_session".to_string(), other),
        ]);

        let pending = unprocessed_keys_for("seslogin_person", Some(unprocessed));
        assert_eq!(pending, vec![key("p1"), key("p2")]);
    }

    #[test]
    fn unprocessed_keys_of_a_table_we_did_not_ask_for_are_ignored() {
        let other = KeysAndAttributes::builder()
            .set_keys(Some(vec![key("s1")]))
            .build()
            .unwrap();
        let unprocessed = HashMap::from([("seslogin_session".to_string(), other)]);
        assert!(unprocessed_keys_for("seslogin_person", Some(unprocessed)).is_empty());
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let delays: Vec<u64> = (1..=4)
            .map(|r| batch_get_backoff(r).as_millis() as u64)
            .collect();
        assert_eq!(delays, vec![50, 100, 200, 400]);
        // Total wait across every retry the loop will make, so the ceiling on a
        // throttled request is predictable.
        assert_eq!(delays.iter().sum::<u64>(), 750);
        // Far beyond the attempt limit it must still terminate at the ceiling rather
        // than overflow the shift.
        assert_eq!(batch_get_backoff(64).as_millis(), 1000);
    }

    #[test]
    fn topic_date_key_format() {
        let date = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        assert_eq!(topic_date_key("42", date), "42#2026-05-01");
    }

    #[test]
    fn nitc_event_key_is_deterministic_and_well_formed() {
        let date = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        let key = nitc_event_key("loc7", "42", date);
        assert_eq!(key, "loc7#42#2026-05-01");
        // Same tuple always yields the same key — this is what lets the conditional
        // put dedup concurrent creates.
        assert_eq!(key, nitc_event_key("loc7", "42", date));
        // Contains '#', so it can never collide with a 12-char nanoid id.
        assert!(key.contains('#'));
    }

    #[test]
    fn nitc_event_key_distinguishes_tuples() {
        let date = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        let other_date = NaiveDate::from_ymd_opt(2026, 5, 2).unwrap();
        let base = nitc_event_key("loc7", "42", date);
        assert_ne!(base, nitc_event_key("loc8", "42", date));
        assert_ne!(base, nitc_event_key("loc7", "43", date));
        assert_ne!(base, nitc_event_key("loc7", "42", other_date));
    }

    fn full_client_info() -> crate::client_info::ClientInfo {
        crate::client_info::ClientInfo {
            env: Some("test".to_string()),
            origin: Some("https://test.seslogin.com".to_string()),
            api_url: Some("https://api.example/".to_string()),
            profile: Some("default".to_string()),
            user_agent: Some("Mozilla/5.0".to_string()),
            screen: Some("1280x800@2".to_string()),
            display_mode: Some("standalone".to_string()),
            timezone: Some("Australia/Sydney".to_string()),
            clock_skew_secs: Some(-42),
            uptime_secs: Some(3600),
            pending_version: Some("abc1234".to_string()),
            contact_failures: Some(7),
        }
    }

    /// The write path and the hydration path name these attributes independently, so a
    /// rename on one side would otherwise silently start dropping a field on read.
    #[test]
    fn client_info_round_trips_through_dynamodb_attributes() {
        let info = full_client_info();
        let mut fields: Vec<(&str, AttributeValue)> =
            vec![("id", AttributeValue::S("s1".to_string()))];
        fields.push(("location_id", AttributeValue::S("loc1".to_string())));
        let attributes = client_info_attributes(&info);
        for (attr, value) in &attributes {
            fields.push((attr, value.clone().expect("every field is populated")));
        }

        let session: db::Session = item(&fields).try_into().unwrap();
        assert_eq!(session.client_info, Some(info));
    }

    /// A field the client didn't report becomes a REMOVE, never a stored Null — writing
    /// Null is what broke category creation, and the same rule holds here.
    #[test]
    fn unreported_client_info_fields_have_no_attribute_value() {
        let info = crate::client_info::ClientInfo {
            env: Some("prod".to_string()),
            ..Default::default()
        };
        let attributes = client_info_attributes(&info);
        let set: Vec<&str> = attributes
            .iter()
            .filter(|(_, value)| value.is_some())
            .map(|(attr, _)| *attr)
            .collect();
        assert_eq!(set, vec!["client_env"]);
    }

    /// An item with none of the attributes is a kiosk that has never reported, not one
    /// that reported a snapshot of nothings.
    #[test]
    fn a_session_with_no_client_attributes_has_no_client_info() {
        let session: db::Session = item(&[
            ("id", AttributeValue::S("s1".to_string())),
            ("location_id", AttributeValue::S("loc1".to_string())),
        ])
        .try_into()
        .unwrap();
        assert_eq!(session.client_info, None);
        assert_eq!(session.client_info_updated_at, None);
    }

    /// A session written before versions existed reads as 0, so the first bump (which
    /// creates `v` at 1) is still newer than anything a kiosk holds for it.
    #[test]
    fn a_session_with_no_version_reads_as_zero() {
        let session: db::Session = item(&[
            ("id", AttributeValue::S("s1".to_string())),
            ("location_id", AttributeValue::S("loc1".to_string())),
        ])
        .try_into()
        .unwrap();
        assert_eq!(session.version, 0);
    }

    #[test]
    fn a_session_reads_its_version() {
        let session: db::Session = item(&[
            ("id", AttributeValue::S("s1".to_string())),
            ("location_id", AttributeValue::S("loc1".to_string())),
            ("v", AttributeValue::N("7".to_string())),
        ])
        .try_into()
        .unwrap();
        assert_eq!(session.version, 7);
    }

    #[test]
    fn returned_version_reads_the_bumped_attribute() {
        let attrs = raw(&[("v", AttributeValue::N("3".to_string()))]);
        assert_eq!(super::returned_version(Some(&attrs)).unwrap(), 3);
        assert!(super::returned_version(None).is_err());
    }

    /// Every attribute this module writes is prefixed, so it can never collide with an
    /// existing session attribute (`name`, `code`, `config`, ...).
    #[test]
    fn client_info_attributes_are_namespaced() {
        for (attr, _) in client_info_attributes(&full_client_info()) {
            assert!(attr.starts_with("client_"), "{attr} is not namespaced");
        }
    }

    #[test]
    fn trophy_rows_round_trip() {
        let holder = db::TrophyHolder {
            location_id: "loc".into(),
            trophy_id: "boots".into(),
            person_id: "p1".into(),
            value: 31.5,
            best_value: 40.0,
            claimed_at: 1_700_000_000,
            reign_started_at: 1_690_000_000,
            claim_period_id: None,
            version: 99,
        };
        let item = trophy_holder_item(&holder, 3);
        assert_eq!(item["sk"], AttributeValue::S("holder#boots".into()));
        assert!(!item.contains_key("claim_period_id"), "absent, never Null");
        let read: db::TrophyHolder = Item(item).try_into().unwrap();
        assert_eq!(
            read,
            db::TrophyHolder {
                version: 3,
                ..holder
            }
        );

        let reign = db::TrophyReign {
            location_id: "loc".into(),
            trophy_id: "kettle".into(),
            person_id: "p1".into(),
            value: 9.0,
            started_at: 1_600_000_000,
            ended_at: 1_700_000_000,
            end_reason: db::TrophyEndReason::AgedOut,
            ended_by_person_id: Some("p2".into()),
            ended_by_value: Some(11.0),
        };
        let item = trophy_reign_item(&reign);
        assert_eq!(
            item["sk"],
            AttributeValue::S("reign#kettle#1600000000#p1".into())
        );
        assert_eq!(item["end_reason"], AttributeValue::S("aged-out".into()));
        let read: db::TrophyReign = Item(item).try_into().unwrap();
        assert_eq!(read, reign);

        let notice = db::TrophyNotice {
            location_id: "loc".into(),
            person_id: "p1".into(),
            trophy_id: "kettle".into(),
            kind: db::TrophyNoticeKind::Lost,
            other_person_id: None,
            value: 9.0,
            at: 42,
        };
        let item = trophy_notice_item(&notice);
        assert_eq!(
            item["sk"],
            AttributeValue::S("notice#p1#kettle#0000000042".into())
        );
        assert!(!item.contains_key("other_person_id"));
        let read: db::TrophyNotice = Item(item).try_into().unwrap();
        assert_eq!(read, notice);
    }

    #[test]
    fn trophy_reign_keys_sort_by_start_time() {
        let reign = |started_at| db::TrophyReign {
            location_id: "loc".into(),
            trophy_id: "owl".into(),
            person_id: "p".into(),
            value: 1.0,
            started_at,
            ended_at: started_at + 1,
            end_reason: db::TrophyEndReason::Stolen,
            ended_by_person_id: None,
            ended_by_value: None,
        };
        assert!(
            db::trophy_reign_sk(&reign(999_999_999)) < db::trophy_reign_sk(&reign(1_000_000_000))
        );
        assert!(db::trophy_reign_sk(&reign(5)).starts_with(&db::trophy_reign_prefix("owl")));
    }
}
