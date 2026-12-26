//! Kiosk tools: `list_kiosks`, `get_kiosk`, `update_kiosk`, `delete_kiosk`, and the
//! offline alert ones, `update_kiosk_offline_alert` and `list_location_users`.
//!
//! A kiosk is a `Session` record: a device that signs members in and out at a
//! location. These mirror the admin Kiosks page (`SessionsList`, `SessionsEdit`).
//!
//! **Deliberately not exposed:** enrolling a kiosk, `pendingEnrollmentKey`,
//! and `bindKioskDevice`. A device is only bound to a location by a person scanning its
//! QR code in the browser, so the descriptions point the user to the admin site's
//! Kiosks page for those.
//!
//! Access: `Location.sessions` and `Query.session(id)` both check the caller's grant
//! for the kiosk's location (`Query.session` also lets a kiosk read itself, but a
//! user must pass an id and is checked the same way). The tools check it again
//! ([`ToolCtx::require_location_read`]) before returning any kiosk data, so they stay
//! safe if a resolver ever changes. `updateSession` and `deleteSession` require an
//! Admin grant for the kiosk's location, so a Read only user is refused.
//!
//! The site's edit form sends every field, with `config` as a JSON string and an
//! empty string for "no health check URL"; `updateSession` clears whatever it is not
//! given. `update_kiosk` therefore fetches the kiosk and overlays only the arguments
//! passed, taking `config` as an object. The backend does not refuse to edit or delete
//! a leftover whose key was released (`keyReleasedAt` set); the site just hides Edit
//! for it, and these tools say so rather than add a rule of their own.
//!
//! `offlineAlert` (who is emailed when the kiosk goes offline) is null unless the caller
//! is an Admin of the kiosk's unit or a super user, as `Session.offlineAlert` decides;
//! `update_kiosk_offline_alert` likewise overlays its arguments on the current settings.

use serde_json::{Value, json};

use super::super::args::{self, Field, Kind, ToolError};
use super::super::{ToolCtx, ToolOutcome, rename_root};
use super::{Effect, id_property, input_schema, tool};
use crate::app::{App, HasDb, HasMail, HasQueues, HasRealtime};

/// A `Session`'s fields, as the Kiosks page and its edit form show them. Never the
/// public key; the fingerprint is the short hash the kiosk itself displays.
const KIOSK_SELECTION: &str = "id name locationId lastContact clientVersion version \
     keyEnrolled keyFingerprint keyExpiresAt keyReleasedAt reactivatable \
     healthcheckUrl config createdAt updatedAt \
     clientInfo { env origin apiUrl profile userAgent screen displayMode timezone \
     clockSkewSecs uptimeSecs pendingVersion contactFailures updatedAt } \
     offlineAlert { enabled afterSeconds effectiveAfterSeconds thresholdOptions \
     recipients { userId email qualifies } }";

/// Where to send the user for what these tools cannot do, repeated in descriptions.
const ENROL_ELSEWHERE: &str = "To add a kiosk, or bring back one that has expired, use the \
    admin site's Kiosks page: a device is only set up by a person scanning its QR code in \
    the browser, which these tools cannot do.";

pub(super) fn catalogue() -> Vec<Value> {
    let kiosk_id = || id_property("The kiosk's id, from `list_kiosks`.");
    vec![
        tool(
            "list_kiosks",
            "List kiosks",
            &format!(
                "List a location's kiosks (devices that sign members in and out), most \
                 recently in contact first: name, `lastContact`, client version, device-key \
                 `keyFingerprint` and `keyExpiresAt` (a key-enrolled kiosk stops working when \
                 it passes, after two weeks offline; both null once the key was released), \
                 `reactivatable`, `healthcheckUrl`, `config`, what the kiosk last reported \
                 about itself (`clientInfo`) and, for the unit's Admins only, who is \
                 emailed when it goes offline (`offlineAlert`, null for anyone else). `keyReleasedAt` set means the device was set up \
                 again as a different kiosk, so this entry no longer works and is only a \
                 leftover to delete. Needs an Admin, Read only or super-user grant for the \
                 location; get ids from `list_locations`. {ENROL_ELSEWHERE}"
            ),
            input_schema(
                json!({ "locationId": id_property("The location's id, from `list_locations`.") }),
                &["locationId"],
            ),
            Effect::Read,
        ),
        tool(
            "get_kiosk",
            "Get kiosk",
            "One kiosk's details, in the same shape as `list_kiosks` (including `config`, \
             `healthcheckUrl` and `clientInfo`). Needs a grant for the kiosk's location.",
            input_schema(json!({ "id": kiosk_id() }), &["id"]),
            Effect::Read,
        ),
        tool(
            "update_kiosk",
            "Update kiosk",
            &format!(
                "Change a kiosk's name, `config` or `healthcheckUrl`. Only the fields you pass \
                 change; anything omitted keeps its current value. `config` is a JSON object \
                 (the kiosk's settings, e.g. `status`, `theme`, `guests`, `interfaceMode`; \
                 `quickPickCategories` is on unless set to `false`) that replaces \
                 the whole current one, so start from `get_kiosk`'s \
                 `config`; `{{}}` resets it. `healthcheckUrl` must be an absolute http or https \
                 URL of at most 255 characters: passing `null` (or an empty string) clears it, \
                 leaving it out keeps it. A kiosk that is online picks the change up straight \
                 away; one that is not gets it when it next checks in. The site does not offer \
                 editing a leftover with `keyReleasedAt` set, since it can never work again. \
                 Needs an Admin (or super-user) grant for the kiosk's location; Read only users \
                 are refused. {ENROL_ELSEWHERE}"
            ),
            input_schema(
                json!({
                    "id": kiosk_id(),
                    "name": { "type": "string", "description": "New name." },
                    "config": {
                        "type": "object",
                        "description": "New kiosk settings, replacing the current config entirely.",
                    },
                    "healthcheckUrl": {
                        "type": ["string", "null"],
                        "description": "New health check URL; null clears it.",
                    },
                }),
                &["id"],
            ),
            Effect::Update,
        ),
        tool(
            "update_kiosk_offline_alert",
            "Update kiosk offline alerts",
            "Choose who is emailed when a kiosk stops checking in, and after how long. Each \
             person gets one email when it goes offline and one when it is back. Only the \
             fields you pass change. `enabled` turns the emails on or off (off by default: \
             some kiosks are switched off between uses). `afterSeconds` must be one of the \
             kiosk's `offlineAlert.thresholdOptions` (from `get_kiosk`: 1800, 3600, 14400 or \
             86400, plus 900 for a kiosk running the preprod version), or null for the \
             shortest. `userIds` replaces the whole list: each must be an enabled user with \
             an Admin or Read only role at the kiosk's unit (see `list_location_users`), \
             though someone already chosen who has since lost access may stay until removed \
             (they are not emailed). Turning the emails on needs at least one person. Needs \
             an Admin (or super-user) grant for the kiosk's location.",
            input_schema(
                json!({
                    "id": kiosk_id(),
                    "enabled": { "type": "boolean", "description": "Send offline alerts." },
                    "afterSeconds": {
                        "type": ["integer", "null"],
                        "description": "How long since the kiosk last checked in before it counts as offline; null for the default.",
                    },
                    "userIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "The users to email, replacing the current list.",
                    },
                }),
                &["id"],
            ),
            Effect::Update,
        ),
        tool(
            "list_location_users",
            "List location users",
            "The enabled users with an Admin or Read only role at a location, by email: the \
             people who can be chosen for a kiosk's offline alerts \
             (`update_kiosk_offline_alert`). Super users without a role there are not listed. \
             Needs an Admin (or super-user) grant for the location, since it shows everyone's \
             email address.",
            input_schema(
                json!({ "locationId": id_property("The location's id, from `list_locations`.") }),
                &["locationId"],
            ),
            Effect::Read,
        ),
        tool(
            "delete_kiosk",
            "Delete kiosk",
            "Delete (soft-delete) a kiosk. The computer using it can no longer sign anyone in \
             or out until it is set up again by scanning its QR code on the admin site's Kiosks \
             page; this cannot be undone from here. Also how to remove a leftover with \
             `keyReleasedAt` set. Needs an Admin (or super-user) grant for the kiosk's \
             location; Read only users are refused.",
            input_schema(json!({ "id": kiosk_id() }), &["id"]),
            Effect::Destructive,
        ),
    ]
}

pub(super) async fn call<A>(ctx: &ToolCtx<'_, A>, name: &str, a: &Value) -> Option<ToolOutcome>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let result = match name {
        "list_kiosks" => list_kiosks(ctx, a).await,
        "get_kiosk" => get_kiosk(ctx, a).await,
        "update_kiosk" => update_kiosk(ctx, a).await,
        "delete_kiosk" => delete_kiosk(ctx, a).await,
        "update_kiosk_offline_alert" => update_kiosk_offline_alert(ctx, a).await,
        "list_location_users" => list_location_users(ctx, a).await,
        _ => return None,
    };
    Some(result.into())
}

async fn list_kiosks<A>(ctx: &ToolCtx<'_, A>, a: &Value) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let location_id = args::str_arg(a, "locationId")?;
    ctx.require_location_read(location_id)?;
    let doc = format!(
        "query McpKiosks($id: ID!) {{ location(id: $id) {{ sessions {{ {KIOSK_SELECTION} }} }} }}"
    );
    let data = ctx.graphql(&doc, json!({ "id": location_id })).await?;
    let mut kiosks = data["location"]["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // Most recent contact first, like the admin page; a kiosk never heard from goes last.
    kiosks.sort_by_key(|k| std::cmp::Reverse(k["lastContact"].as_i64()));
    Ok(json!({ "kiosks": kiosks }))
}

/// Fetch a kiosk and check the caller may see it.
async fn fetch_kiosk<A>(ctx: &ToolCtx<'_, A>, id: &str) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let doc = format!("query McpKiosk($id: ID!) {{ session(id: $id) {{ {KIOSK_SELECTION} }} }}");
    let data = ctx.graphql(&doc, json!({ "id": id })).await?;
    let kiosk = data["session"].clone();
    ctx.require_location_read(kiosk["locationId"].as_str().unwrap_or_default())?;
    Ok(kiosk)
}

async fn get_kiosk<A>(ctx: &ToolCtx<'_, A>, a: &Value) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let kiosk = fetch_kiosk(ctx, args::str_arg(a, "id")?).await?;
    Ok(json!({ "kiosk": kiosk }))
}

async fn update_kiosk<A>(ctx: &ToolCtx<'_, A>, a: &Value) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let id = args::str_arg(a, "id")?;
    if args::has_arg(a, "config") && !a["config"].is_object() {
        return Err(vec![
            "Invalid \"config\" argument: must be a JSON object (use {} to reset it)".into(),
        ]);
    }
    // The mutation takes every field and clears the ones it is not given, so overlay the
    // arguments on the current record. The read is checked here; `updateSession` itself
    // requires an Admin grant.
    let current = fetch_kiosk(ctx, id).await?;
    let mut vars = args::merge_update(
        &current,
        a,
        &[
            Field::new("name", Kind::Str),
            Field::new("config", Kind::Json),
            Field::new("healthcheckUrl", Kind::Str).nullable(),
        ],
    )?;
    // The mutation takes `config` as a JSON string, though it returns it as an object.
    if let Some(config) = vars.get_mut("config").filter(|c| !c.is_null()) {
        *config = Value::String(config.to_string());
    }
    vars.insert("id".into(), json!(id));
    let doc = format!(
        "mutation McpUpdateKiosk($id: ID!, $name: String!, $config: String, \
         $healthcheckUrl: String) {{ updateSession(id: $id, name: $name, config: $config, \
         healthcheckUrl: $healthcheckUrl) {{ {KIOSK_SELECTION} }} }}"
    );
    rename_root(
        ctx.graphql(&doc, Value::Object(vars)).await,
        "updateSession",
        "kiosk",
    )
}

async fn update_kiosk_offline_alert<A>(ctx: &ToolCtx<'_, A>, a: &Value) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let id = args::str_arg(a, "id")?;
    let current = fetch_kiosk(ctx, id).await?;
    let Some(alert) = current["offlineAlert"].as_object() else {
        return Err(vec![
            "Not authorized: only an Admin of the kiosk's unit can change its offline alerts"
                .into(),
        ]);
    };
    let current = json!({
        "enabled": alert.get("enabled"),
        "afterSeconds": alert.get("afterSeconds"),
        "userIds": alert
            .get("recipients")
            .and_then(Value::as_array)
            .map(|r| r.iter().map(|r| r["userId"].clone()).collect::<Vec<_>>()),
    });
    let mut vars = args::merge_update(
        &current,
        a,
        &[
            Field::new("enabled", Kind::Bool),
            Field::new("afterSeconds", Kind::Int).nullable(),
            Field::new("userIds", Kind::StrArray),
        ],
    )?;
    vars.insert("id".into(), json!(id));
    let doc = format!(
        "mutation McpUpdateKioskOfflineAlert($id: ID!, $enabled: Boolean!, \
         $afterSeconds: Int, $userIds: [ID!]!) {{ updateSessionOfflineAlert(id: $id, \
         enabled: $enabled, afterSeconds: $afterSeconds, userIds: $userIds) \
         {{ {KIOSK_SELECTION} }} }}"
    );
    rename_root(
        ctx.graphql(&doc, Value::Object(vars)).await,
        "updateSessionOfflineAlert",
        "kiosk",
    )
}

async fn list_location_users<A>(ctx: &ToolCtx<'_, A>, a: &Value) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let location_id = args::str_arg(a, "locationId")?;
    ctx.require_location_read(location_id)?;
    let data = ctx
        .graphql(
            "query McpLocationUsers($id: ID!) { location(id: $id) { usersWithAccess { id email role } } }",
            json!({ "id": location_id }),
        )
        .await?;
    Ok(json!({ "users": data["location"]["usersWithAccess"] }))
}

async fn delete_kiosk<A>(ctx: &ToolCtx<'_, A>, a: &Value) -> Result<Value, ToolError>
where
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
{
    let id = args::str_arg(a, "id")?;
    ctx.graphql(
        "mutation McpDeleteKiosk($id: ID!) { deleteSession(id: $id) }",
        json!({ "id": id }),
    )
    .await?;
    Ok(json!({ "deleted": true, "id": id }))
}
