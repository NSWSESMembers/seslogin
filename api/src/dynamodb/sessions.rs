//! The `session` table: hydration and [`db::SessionStore`].

use std::collections::HashMap;

use anyhow::anyhow;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::types::{AttributeValue, ReturnConsumedCapacity, ReturnValue};

use crate::db::{self, Error, ListSessionsQuery, Session, new_id};
use crate::request_metrics::DdbCallKind as CapKind;

use super::{
    Handler, HydrationError, Item, client_info_attributes, hydrate_item, map_update_err, query_all,
    record_capacity, returned_version, sdk_err_msg, version_condition,
};

impl TryInto<Session> for Item {
    type Error = HydrationError;
    fn try_into(self) -> Result<Session, Self::Error> {
        Ok(Session {
            id: self.id()?,
            name: self.string_field("name")?.unwrap_or_default(),
            location_id: self
                .string_field("location_id")?
                .ok_or_else(|| anyhow!("Session missing location_id"))?,
            active: self.has_field("active"),
            last_contact: self.i64_field("last_contact")?.map(|i| i as u64),
            client_version: self.string_field("client_version")?,
            client_info: {
                // Every field is optional, so an all-absent snapshot is indistinguishable
                // from never having reported — represent that as `None` rather than a
                // struct full of nothing.
                let info = crate::client_info::ClientInfo {
                    env: self.string_field("client_env")?,
                    origin: self.string_field("client_origin")?,
                    api_url: self.string_field("client_api_url")?,
                    profile: self.string_field("client_profile")?,
                    user_agent: self.string_field("client_user_agent")?,
                    screen: self.string_field("client_screen")?,
                    display_mode: self.string_field("client_display_mode")?,
                    timezone: self.string_field("client_timezone")?,
                    clock_skew_secs: self.i64_field("client_clock_skew_secs")?,
                    uptime_secs: self.i64_field("client_uptime_secs")?.map(|i| i as u64),
                    pending_version: self.string_field("client_pending_version")?,
                    contact_failures: self.i64_field("client_contact_failures")?.map(|i| i as u64),
                };
                (info != crate::client_info::ClientInfo::default()).then_some(info)
            },
            client_info_updated_at: self.i64_field("client_info_updated_at")?.map(|i| i as u64),
            config: {
                let raw = self.string_field("config")?;
                match raw {
                    None => serde_json::Map::new(),
                    Some(s) if s.trim().is_empty() => serde_json::Map::new(),
                    Some(s) => serde_json::from_str(&s)
                        .map_err(|e| anyhow!("Invalid session config JSON object: {}", e))?,
                }
            },
            healthcheck_url: self.string_field("healthcheck_url")?,
            key_fingerprint: self.string_field("key_fingerprint")?,
            key_expires_at: self.i64_field("key_expires_at")?.map(|i| i as u64),
            key_released_at: self.i64_field("key_released_at")?.map(|i| i as u64),
            retired_at: self.i64_field("retired_at")?.map(|i| i as u64),
            // 0, not 1, for a row written before versions existed: its first bump
            // (`ADD v` creates the attribute at 1) must read as newer than what a kiosk
            // already holds for it.
            version: self.i64_field("v")?.unwrap_or(0) as u64,
            offline_alert: db::OfflineAlert {
                enabled: self.bool_field("offline_alert_enabled")?.unwrap_or(false),
                after_secs: self
                    .i64_field("offline_alert_after_secs")?
                    .map(|i| i as u64),
                user_ids: {
                    let mut ids = self.string_set_field("offline_alert_user_ids")?;
                    ids.sort();
                    ids
                },
                alerted_last_contact: self
                    .i64_field("offline_alerted_last_contact")?
                    .map(|i| i as u64),
            },
            created_at: self.i64_field("created_at")?.map(|i| i as u64),
            updated_at: self.i64_field("updated_at")?.map(|i| i as u64),
        })
    }
}

/// The row and the [`Session`] for a new key-enrolled session.
fn new_session_item(
    id: &str,
    location_id: &str,
    name: &str,
    config: &serde_json::Map<String, serde_json::Value>,
    healthcheck_url: Option<&str>,
    key: db::SessionKeyParams<'_>,
    now: u64,
) -> db::Result<(HashMap<String, AttributeValue>, Session)> {
    let id = id.to_string();
    let serialized_config =
        serde_json::to_string(config).map_err(|e| Error::TypeConversion(e.to_string()))?;
    let mut item = HashMap::from([
        ("id".to_string(), AttributeValue::S(id.clone())),
        ("name".to_string(), AttributeValue::S(name.to_string())),
        (
            "location_id".to_string(),
            AttributeValue::S(location_id.to_string()),
        ),
        (
            "last_contact".to_string(),
            AttributeValue::N(now.to_string()),
        ),
        ("config".to_string(), AttributeValue::S(serialized_config)),
        ("created_at".to_string(), AttributeValue::N(now.to_string())),
        ("updated_at".to_string(), AttributeValue::N(now.to_string())),
        ("active".to_string(), AttributeValue::N("1".to_string())),
        ("v".to_string(), AttributeValue::N("1".to_string())),
        (
            "key_fingerprint".to_string(),
            AttributeValue::S(key.fingerprint.to_string()),
        ),
        (
            "key_expires_at".to_string(),
            AttributeValue::N(key.expires_at.to_string()),
        ),
    ]);
    if let Some(healthcheck_url) = healthcheck_url {
        item.insert(
            "healthcheck_url".to_string(),
            AttributeValue::S(healthcheck_url.to_string()),
        );
    }
    let session = Session {
        id,
        name: name.to_string(),
        location_id: location_id.to_string(),
        active: true,
        last_contact: Some(now),
        client_version: None,
        // A kiosk reports itself on its first authenticated request, not at creation.
        client_info: None,
        client_info_updated_at: None,
        config: config.clone(),
        healthcheck_url: healthcheck_url.map(str::to_string),
        key_fingerprint: Some(key.fingerprint.to_string()),
        key_expires_at: Some(key.expires_at),
        key_released_at: None,
        retired_at: None,
        version: 1,
        offline_alert: db::OfflineAlert::default(),
        created_at: Some(now),
        updated_at: Some(now),
    };
    Ok((item, session))
}

/// Which item of a [`db::SessionStore::bind_session_key`] transaction made it fail: the
/// `kiosk_key` row first, then the holder if there is one, then the target, then the
/// unconditional enrollment-record delete and the target's old key row. `Err(())` when
/// it was cancelled by a concurrent transaction rather than a failed condition, `None`
/// when it wasn't cancelled at all.
fn bind_conflict(
    e: &SdkError<aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError>,
    holders: usize,
) -> Option<Result<db::SessionKeyBindConflict, ()>> {
    let SdkError::ServiceError(se) = e else {
        return None;
    };
    let aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError::TransactionCanceledException(tce) = se.err() else {
        return None;
    };
    let reasons = tce.cancellation_reasons();
    let failed = reasons
        .iter()
        .position(|r| r.code() == Some("ConditionalCheckFailed"));
    Some(match failed {
        Some(0) => Ok(db::SessionKeyBindConflict::Enrollment),
        Some(i) if i <= holders => Ok(db::SessionKeyBindConflict::Holder),
        // The target, or its old key's row (bound elsewhere): either way, the kiosk
        // being moved isn't as it was read.
        Some(_) => Ok(db::SessionKeyBindConflict::Target),
        None => Err(()),
    })
}

impl db::SessionStore for Handler {
    async fn get_sessions<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<Session>>> {
        self.get_records("session", ids).await
    }
    async fn get_session_consistent(&self, id: &str) -> db::Result<Option<Session>> {
        let resp = self
            .client
            .get_item()
            .table_name(self.table_name("session"))
            .key("id", AttributeValue::S(id.to_string()))
            .consistent_read(true)
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity(
            "get_session_consistent",
            resp.consumed_capacity(),
            CapKind::Read,
        );
        match resp.item {
            Some(item) => Ok(Some(hydrate_item(item)?)),
            None => Ok(None),
        }
    }
    async fn list_sessions(&self, query: ListSessionsQuery) -> db::Result<Vec<Session>> {
        query_all("list_sessions", || {
            let builder = self
                .client
                .query()
                .table_name(self.table_name("session"))
                .expression_attribute_values(":active", AttributeValue::N("1".to_string()));
            match &query {
                ListSessionsQuery::ByLocation(location_id) => builder
                    .index_name("active-location_id-index")
                    .key_condition_expression("active = :active AND location_id = :location_id")
                    .expression_attribute_values(
                        ":location_id",
                        AttributeValue::S(location_id.to_string()),
                    ),
            }
        })
        .await
    }
    async fn create_session(
        &self,
        location_id: &str,
        name: &str,
        config: &serde_json::Map<String, serde_json::Value>,
        healthcheck_url: Option<&str>,
        key: db::SessionKeyParams<'_>,
    ) -> db::Result<Session> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let (item, session) = new_session_item(
            &new_id(),
            location_id,
            name,
            config,
            healthcheck_url,
            key,
            crate::clock::now_sec(),
        )?;
        let resp = self
            .client
            .put_item()
            .table_name(self.table_name("session"))
            .set_item(Some(item))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
            .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
        record_capacity("create_session", resp.consumed_capacity(), CapKind::Write);
        Ok(session)
    }
    async fn bind_session_key(
        &self,
        bind: db::SessionKeyBind<'_>,
    ) -> db::Result<Result<db::SessionKeyBound, db::SessionKeyBindConflict>> {
        use aws_sdk_dynamodb::types::{Put, TransactWriteItem, Update};
        use db::KioskKeyStore as _;
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        let build_err =
            |e: aws_sdk_dynamodb::error::BuildError| Error::Infrastructure(e.to_string());
        let sessions = self.table_name("session");
        let now = AttributeValue::N(bind.now.to_string());
        let one = AttributeValue::N("1".to_string());
        let fp = AttributeValue::S(bind.key.fingerprint.to_string());
        let target_id = match bind.target {
            db::SessionKeyTarget::New { .. } => new_id(),
            db::SessionKeyTarget::Existing(existing) => existing.id.clone(),
        };
        let mut items = Vec::with_capacity(5);

        // The key row decides: still at the version read, and the device still asking.
        // Binding it uses the request up, so of two binds of one device only one wins.
        let (key_cond, key_version) = if bind.key_version == 0 {
            ("attribute_not_exists(v)", None)
        } else {
            (
                "v = :kv",
                Some(AttributeValue::N(bind.key_version.to_string())),
            )
        };
        let mut key_update = Update::builder()
            .table_name(self.table_name("kiosk_key"))
            .key("fingerprint", fp.clone())
            .condition_expression(format!("{key_cond} AND request_expires_at > :now"))
            .update_expression(
                "SET public_key = :pk, session_id = :s, bound_at = :now \
                 REMOVE #ttl, requested_at, request_expires_at ADD v :one",
            )
            .expression_attribute_names("#ttl", "ttl")
            .expression_attribute_values(":pk", AttributeValue::S(bind.key.public_key.to_string()))
            .expression_attribute_values(":s", AttributeValue::S(target_id.clone()))
            .expression_attribute_values(":now", now.clone())
            .expression_attribute_values(":one", one.clone());
        if let Some(key_version) = key_version {
            key_update = key_update.expression_attribute_values(":kv", key_version);
        }
        items.push(
            TransactWriteItem::builder()
                .update(key_update.build().map_err(build_err)?)
                .build(),
        );

        // Release the key from the session the row was bound to, as
        // `SessionUpdateShape::ReleaseKey` does, while it still holds it at the version read.
        if let Some(holder) = bind.release {
            let (cond, version) = version_condition(holder.version);
            let mut update = Update::builder()
                .table_name(&sessions)
                .key("id", AttributeValue::S(holder.id.clone()))
                .condition_expression(format!("key_fingerprint = :fp AND {cond}"))
                .update_expression(
                    "SET updated_at = :now, key_released_at = :now \
                     REMOVE key_fingerprint, public_key, key_expires_at ADD v :one",
                )
                .expression_attribute_values(":fp", fp.clone())
                .expression_attribute_values(":now", now.clone())
                .expression_attribute_values(":one", one.clone());
            if let Some(version) = version {
                update = update.expression_attribute_values(":v", version);
            }
            items.push(
                TransactWriteItem::builder()
                    .update(update.build().map_err(build_err)?)
                    .build(),
            );
        }

        let session = match bind.target {
            db::SessionKeyTarget::New {
                location_id,
                name,
                config,
                healthcheck_url,
            } => {
                let (item, session) = new_session_item(
                    &target_id,
                    location_id,
                    name,
                    config,
                    healthcheck_url,
                    bind.key,
                    bind.now,
                )?;
                items.push(
                    TransactWriteItem::builder()
                        .put(
                            Put::builder()
                                .table_name(&sessions)
                                .set_item(Some(item))
                                .condition_expression("attribute_not_exists(id)")
                                .build()
                                .map_err(build_err)?,
                        )
                        .build(),
                );
                session
            }
            db::SessionKeyTarget::Existing(existing) => {
                // Conditional on `active` (a deleted or retired kiosk can't come back this
                // way) and on the version the admin chose it at.
                let (cond, version) = version_condition(existing.version);
                let mut update = Update::builder()
                    .table_name(&sessions)
                    .key("id", AttributeValue::S(existing.id.clone()))
                    .condition_expression(format!("attribute_exists(active) AND {cond}"))
                    .update_expression(
                        // The key's public half is on its `kiosk_key` row. Sessions no
                        // longer keep it, so `public_key` here and in the other key
                        // writes only clears it from rows written before.
                        "SET key_fingerprint = :fp, key_expires_at = :exp, updated_at = :now \
                         REMOVE key_released_at, public_key ADD v :one",
                    )
                    .expression_attribute_values(":fp", fp.clone())
                    .expression_attribute_values(
                        ":exp",
                        AttributeValue::N(bind.key.expires_at.to_string()),
                    )
                    .expression_attribute_values(":now", now.clone())
                    .expression_attribute_values(":one", one.clone());
                if let Some(version) = version {
                    update = update.expression_attribute_values(":v", version);
                }
                items.push(
                    TransactWriteItem::builder()
                        .update(update.build().map_err(build_err)?)
                        .build(),
                );
                Session {
                    key_fingerprint: Some(bind.key.fingerprint.to_string()),
                    key_expires_at: Some(bind.key.expires_at),
                    key_released_at: None,
                    version: existing.version + 1,
                    updated_at: Some(bind.now),
                    ..existing.clone()
                }
            }
        };

        // A rekeyed kiosk's old key is bound to nothing now. Its row is unbound only if
        // it is this kiosk's; a missing or unbound one has nothing of this kiosk's to
        // remove, and one bound elsewhere means the kiosk isn't as it was read.
        if let db::SessionKeyTarget::Existing(existing) = bind.target
            && let Some(old) = existing.key_fingerprint.as_deref()
            && old != bind.key.fingerprint
            && let Some(old_row) = self.get_kiosk_key(old).await?
            && let Some(holder) = old_row.session_id.as_deref()
        {
            if holder != existing.id {
                return Ok(Err(db::SessionKeyBindConflict::Target));
            }
            items.push(self.unbind_kiosk_key_item(&old_row, &existing.id, bind.now)?);
        }

        let resp = match self
            .client
            .transact_write_items()
            .set_transact_items(Some(items))
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                return match bind_conflict(&e, usize::from(bind.release.is_some())) {
                    Some(Ok(conflict)) => Ok(Err(conflict)),
                    Some(Err(())) => Err(Error::Conflict(format!(
                        "another write to key {} was in progress",
                        bind.key.fingerprint
                    ))),
                    None => Err(Error::Infrastructure(sdk_err_msg(e))),
                };
            }
        };
        for capacity in resp.consumed_capacity() {
            record_capacity("bind_session_key", Some(capacity), CapKind::Write);
        }
        Ok(Ok(db::SessionKeyBound {
            session,
            released: bind.release.map(|s| (s.id.clone(), s.version + 1)),
        }))
    }
    async fn update_session(
        &self,
        id: &str,
        change: db::SessionUpdateShape<'_>,
    ) -> db::Result<Option<u64>> {
        if self.read_only {
            return Err(db::Error::MutationDisabled);
        }
        match change {
            db::SessionUpdateShape::Fields {
                name,
                config,
                healthcheck_url,
            } => {
                let config = serde_json::to_string(config)
                    .map_err(|e| Error::TypeConversion(e.to_string()))?;
                let mut request = self
                    .client
                    .update_item()
                    .table_name(self.table_name("session"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .expression_attribute_names("#name", "name")
                    .expression_attribute_values(":name", AttributeValue::S(name.to_string()))
                    .expression_attribute_values(":config", AttributeValue::S(config))
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );

                request = if let Some(healthcheck_url) = healthcheck_url {
                    request
                        .update_expression(
                            "SET #name = :name, config = :config, healthcheck_url = :healthcheck_url, updated_at = :updated_at ADD v :one",
                        )
                        .expression_attribute_values(
                            ":healthcheck_url",
                            AttributeValue::S(healthcheck_url.to_string()),
                        )
                } else {
                    request.update_expression(
                        "SET #name = :name, config = :config, updated_at = :updated_at REMOVE healthcheck_url ADD v :one",
                    )
                };

                let resp = request
                    .expression_attribute_values(":one", AttributeValue::N("1".to_string()))
                    .return_values(ReturnValue::UpdatedNew)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
                record_capacity("update_session", resp.consumed_capacity(), CapKind::Write);
                Ok(Some(returned_version(resp.attributes())?))
            }
            db::SessionUpdateShape::Info {
                client_version,
                client_info,
                extend_key_expires_at,
            } => {
                let unix_time = crate::clock::now_sec();

                let mut update = self
                    .client
                    .update_item()
                    .table_name(self.table_name("session"))
                    .key("id", AttributeValue::S(id.to_string()));

                // Build the SET clause from whichever optional fields are present, always
                // including last_contact.
                let mut set_parts = vec!["last_contact = :last_contact".to_string()];
                let mut remove_parts: Vec<String> = Vec::new();
                if client_version.is_some() {
                    set_parts.push("client_version = :client_version".to_string());
                }
                if extend_key_expires_at.is_some() {
                    set_parts.push("key_expires_at = :key_expires_at".to_string());
                }

                if let Some(info) = client_info {
                    // A snapshot is authoritative: what the client reported is SET, and
                    // what it left out is REMOVEd rather than SET to Null, per the
                    // optional-attribute rule in CLAUDE.md. Stamping the time alongside
                    // records when this snapshot was taken, independently of last_contact.
                    set_parts.push("client_info_updated_at = :client_info_updated_at".to_string());
                    update = update.expression_attribute_values(
                        ":client_info_updated_at",
                        AttributeValue::N(unix_time.to_string()),
                    );
                    for (attr, value) in client_info_attributes(info) {
                        match value {
                            Some(value) => {
                                set_parts.push(format!("{attr} = :{attr}"));
                                update =
                                    update.expression_attribute_values(format!(":{attr}"), value);
                            }
                            None => remove_parts.push(attr.to_string()),
                        }
                    }
                }

                let mut expression = format!("SET {}", set_parts.join(", "));
                if !remove_parts.is_empty() {
                    expression.push_str(&format!(" REMOVE {}", remove_parts.join(", ")));
                }
                update = update.update_expression(expression);

                if let Some(client_version) = client_version {
                    update = update.expression_attribute_values(
                        ":client_version",
                        AttributeValue::S(client_version.to_string()),
                    );
                }
                if let Some(key_expires_at) = extend_key_expires_at {
                    update = update.expression_attribute_values(
                        ":key_expires_at",
                        AttributeValue::N(key_expires_at.to_string()),
                    );
                }

                let resp = update
                    .expression_attribute_values(
                        ":last_contact",
                        AttributeValue::N(unix_time.to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| Error::Infrastructure(sdk_err_msg(e)))?;
                record_capacity("update_session", resp.consumed_capacity(), CapKind::Write);
                Ok(None)
            }
            db::SessionUpdateShape::ExtendKey {
                expires_at,
                fingerprint,
            } => {
                // The condition keeps the write honest: a soft-deleted session (no
                // `active`) or one with no key (no `key_fingerprint`) can never grow a
                // `key_expires_at` attribute, whatever the caller asks for, and one whose
                // key has moved to another computer since it was read is left alone.
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("session"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(active) AND key_fingerprint = :fp")
                    .update_expression(
                        "SET key_expires_at = :key_expires_at, updated_at = :updated_at",
                    )
                    .expression_attribute_values(":fp", AttributeValue::S(fingerprint.to_string()))
                    .expression_attribute_values(
                        ":key_expires_at",
                        AttributeValue::N(expires_at.to_string()),
                    )
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    )
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| {
                        map_update_err(
                            e,
                            format!(
                                "Session {id} is gone or no longer holds the key {fingerprint}"
                            ),
                        )
                    })?;
                record_capacity("update_session", resp.consumed_capacity(), CapKind::Write);
                Ok(None)
            }
            db::SessionUpdateShape::ReleaseKey { fingerprint } => {
                // Same REMOVE list as `Delete` minus `active`: the record stays in its
                // location's kiosk list, it just stops holding the fingerprint, so the
                // device is free to enroll into a new session.
                // `key_released_at` marks it as a leftover that can never come back
                // online; `Session::is_live` reads that.
                //
                // The condition keeps this honest against a race — a reactivation, or
                // another admin enrolling the same device: release only while the row still
                // holds *this* fingerprint. A conditional-check failure surfaces as
                // `NotFound`, which the caller reads as "this key has already moved on".
                let now = AttributeValue::N(crate::clock::now_sec().to_string());
                let version = self
                    .unbind_session_key(
                        "release_session_key",
                        id,
                        Some("attribute_exists(key_fingerprint) AND key_fingerprint = :fp"),
                        "SET updated_at = :now, key_released_at = :now \
                         REMOVE key_fingerprint, public_key, key_expires_at ADD v :one",
                        &[
                            (":fp", AttributeValue::S(fingerprint.to_string())),
                            (":now", now),
                            (":one", AttributeValue::N("1".to_string())),
                        ],
                        || format!("Session {id} no longer holds the key {fingerprint}"),
                    )
                    .await?;
                Ok(Some(version))
            }
            db::SessionUpdateShape::Delete => {
                // Removing `active` soft-deletes the session. Also drop the key fields so
                // a disabled key-enrolled session releases its fingerprint: its next
                // signed request 401s, and the same key is free to re-enroll into a fresh
                // session.
                let version = self
                    .unbind_session_key(
                        "delete_session",
                        id,
                        None,
                        "SET updated_at = :updated_at \
                         REMOVE active, key_fingerprint, public_key, key_expires_at ADD v :one",
                        &[
                            (
                                ":updated_at",
                                AttributeValue::N(crate::clock::now_sec().to_string()),
                            ),
                            (":one", AttributeValue::N("1".to_string())),
                        ],
                        || format!("Session {id} not found"),
                    )
                    .await?;
                Ok(Some(version))
            }
            db::SessionUpdateShape::OfflineAlert {
                enabled,
                after_secs,
                user_ids,
            } => {
                // Every attribute omitted rather than written empty or Null, so a
                // kiosk turned back to the defaults reads exactly like one never set.
                let mut set = vec!["updated_at = :updated_at"];
                let mut remove = Vec::new();
                let mut request = self
                    .client
                    .update_item()
                    .table_name(self.table_name("session"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("attribute_exists(active)")
                    .expression_attribute_values(
                        ":updated_at",
                        AttributeValue::N(crate::clock::now_sec().to_string()),
                    );
                if enabled {
                    set.push("offline_alert_enabled = :enabled");
                    request =
                        request.expression_attribute_values(":enabled", AttributeValue::Bool(true));
                } else {
                    remove.push("offline_alert_enabled");
                }
                if let Some(after_secs) = after_secs {
                    set.push("offline_alert_after_secs = :after_secs");
                    request = request.expression_attribute_values(
                        ":after_secs",
                        AttributeValue::N(after_secs.to_string()),
                    );
                } else {
                    remove.push("offline_alert_after_secs");
                }
                if user_ids.is_empty() {
                    remove.push("offline_alert_user_ids");
                } else {
                    set.push("offline_alert_user_ids = :user_ids");
                    request = request.expression_attribute_values(
                        ":user_ids",
                        AttributeValue::Ss(user_ids.to_vec()),
                    );
                }
                let mut expression = format!("SET {}", set.join(", "));
                if !remove.is_empty() {
                    expression.push_str(&format!(" REMOVE {}", remove.join(", ")));
                }
                let resp = request
                    .update_expression(expression)
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| map_update_err(e, format!("Session {id} not found")))?;
                record_capacity("update_session", resp.consumed_capacity(), CapKind::Write);
                Ok(None)
            }
            db::SessionUpdateShape::OfflineAlerted { last_contact } => {
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("session"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression(
                        "attribute_exists(active) AND last_contact = :lc \
                         AND attribute_not_exists(offline_alerted_last_contact)",
                    )
                    .update_expression("SET offline_alerted_last_contact = :lc")
                    .expression_attribute_values(":lc", AttributeValue::N(last_contact.to_string()))
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| {
                        map_update_err(
                            e,
                            format!("Session {id} has checked in or was alerted since it was read"),
                        )
                    })?;
                record_capacity("update_session", resp.consumed_capacity(), CapKind::Write);
                Ok(None)
            }
            db::SessionUpdateShape::OfflineAlertCleared { last_contact } => {
                let resp = self
                    .client
                    .update_item()
                    .table_name(self.table_name("session"))
                    .key("id", AttributeValue::S(id.to_string()))
                    .condition_expression("offline_alerted_last_contact = :lc")
                    .update_expression("REMOVE offline_alerted_last_contact")
                    .expression_attribute_values(":lc", AttributeValue::N(last_contact.to_string()))
                    .return_consumed_capacity(ReturnConsumedCapacity::Total)
                    .send()
                    .await
                    .map_err(|e| {
                        map_update_err(
                            e,
                            format!("Session {id} no longer holds that offline alert"),
                        )
                    })?;
                record_capacity("update_session", resp.consumed_capacity(), CapKind::Write);
                Ok(None)
            }
            db::SessionUpdateShape::Retire {
                reason,
                unusable_before,
            } => {
                // The same REMOVE list as `Delete`, plus a `retired_at` stamp. The
                // condition re-checks the state the retirement was planned from: a kiosk
                // that has since come back (or been reactivated) has moved the dating
                // timestamp on, so the write fails instead of hiding a working kiosk.
                let condition = match reason {
                    db::RetireReason::KeyReleased => {
                        "attribute_exists(active) AND key_released_at < :before"
                    }
                    db::RetireReason::KeyExpired => {
                        "attribute_exists(active) AND attribute_exists(key_fingerprint) \
                         AND key_expires_at < :before"
                    }
                    db::RetireReason::LegacyIdle => {
                        "attribute_exists(active) AND attribute_not_exists(key_fingerprint) \
                         AND attribute_not_exists(key_released_at) AND last_contact < :before"
                    }
                };
                let version = self
                    .unbind_session_key(
                        "retire_session",
                        id,
                        Some(condition),
                        "SET updated_at = :now, retired_at = :now \
                         REMOVE active, key_fingerprint, public_key, key_expires_at \
                         ADD v :one",
                        &[
                            (":before", AttributeValue::N(unusable_before.to_string())),
                            (
                                ":now",
                                AttributeValue::N(crate::clock::now_sec().to_string()),
                            ),
                            (":one", AttributeValue::N("1".to_string())),
                        ],
                        || format!("Session {id} is no longer retirable as {}", reason.as_str()),
                    )
                    .await?;
                Ok(Some(version))
            }
        }
    }
    async fn scan_sessions(
        &self,
        cursor: Option<db::ScanCursor>,
        limit: i32,
    ) -> db::Result<db::ScanPage<Session>> {
        self.scan_page("scan_sessions", "session", cursor, limit)
            .await
    }
}
