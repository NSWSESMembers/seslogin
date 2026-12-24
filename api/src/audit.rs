//! Audit log: who changed what, recorded for every business database write.
//!
//! [`AuditingHandler`] wraps a [`db::Handler`] and implements it by delegating every
//! method. For each *business* write it reads the entity's "before" state through the
//! inner handler, performs the write, and — only if the write succeeded — records an
//! [`AuditEntry`] with the actor, the affected locations and a field-level diff via
//! [`db::AuditLogStore::put_audit_entry`].
//!
//! **Who** made the write is not a parameter of any `db::Handler` method, so it travels
//! in a task-local, [`AUDIT_CONTEXT`], set at each entry point (the HTTP/GraphQL request
//! handlers, the OAuth token endpoint, the sync jobs, the CLI). The DataLoader spawner
//! copies it into the tasks it spawns (see [`crate::request_metrics::request_spawner`]).
//! A write made with no context in scope is still recorded, with an
//! [`Actor::Unknown`] actor and a warning, rather than dropped.
//!
//! **Auditing is best-effort.** It must never fail or alter a business write: a failed
//! before-read is logged and the write carries on, and a failed `put_audit_entry` (the
//! table not yet created, throttling, …) is logged at `error!` and swallowed — the
//! mutation's own result is returned unchanged.
//!
//! **Adding a write method to [`db::Handler`]** — the trait has no default methods, so
//! the compiler forces a decision here. Classify it: audit it (read before, write,
//! record after), or pass it straight through *and say why* (bookkeeping such as
//! `last_used_at` touches and NITC export state is deliberately not audited).
//!
//! Secrets never reach an entry: token hashes, passkey material, kiosk public keys
//! and OAuth secrets are omitted, or replaced by the string `"[redacted]"`
//! where the fact that the field changed is worth showing.

use std::future::Future;

use serde_json::{Value, json};
use tracing::{error, warn};

mod ephemeral_state;
mod kiosk_keys;

mod login_codes;
mod oauth_grants;
mod passkeys;

mod api_tokens;
mod audit_log;
mod categories;
mod locations;
mod metrics;
mod nitc_events;
mod nitc_groups;
mod people;
mod periods;

use periods::period_create_changes;
mod sessions;
mod test_pagination;
mod trophies;
mod user_tokens;
mod users;

use crate::auth::AuthInfo;
use crate::db::{
    self, AuditAction, AuditEntityType, AuditEntry, AuditFieldChange, Category, Location, Period,
    Person, Session, User,
};

/// Placeholder stored in place of a secret value.
pub const REDACTED: &str = "[redacted]";

// ── Actor and request context ────────────────────────────────────────────────

/// Who made a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    /// A signed-in user. `via` says how they came in when it is not an ordinary web
    /// session: `oauth_grant:<id>` (a connected app, over MCP or GraphQL),
    /// `user_token:<id>` (opaque token) or
    /// `oauth_client:<client_id>` (the OAuth token endpoint acting for them).
    User {
        id: String,
        via: Option<String>,
    },
    /// A member signed in to Tally. `via` is `oauth_grant:<id>`, or
    /// `oauth_client:<client_id>` for the token endpoint acting for them, or
    /// `member_settings` for their own member settings page. A user signed in
    /// alongside is not recorded here: the grant names them.
    Member {
        person_id: String,
        via: Option<String>,
    },
    /// A kiosk.
    Session {
        id: String,
    },
    ApiToken {
        id: String,
    },
    /// A member's single-period edit link.
    PeriodLink {
        period_id: String,
    },
    /// A background job or the CLI, named by `job` (`member-sync`, `cli`, …).
    System {
        job: String,
    },
    /// A request that carried no valid credentials.
    Unauthenticated,
    /// No audit context was in scope — a code path that forgot to set one.
    Unknown,
}

impl Actor {
    /// Stable string stored as `actor_kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::User { .. } => "user",
            Self::Member { .. } => "member",
            Self::Session { .. } => "session",
            Self::ApiToken { .. } => "api_token",
            Self::PeriodLink { .. } => "period_link",
            Self::System { .. } => "system",
            Self::Unauthenticated => "unauthenticated",
            Self::Unknown => "unknown",
        }
    }

    /// Stored as `actor_id`: the user/session/token id, the member (person) id, the
    /// period id for a period link, or the job name for a system actor.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::User { id, .. } | Self::Session { id } | Self::ApiToken { id } => Some(id),
            Self::Member { person_id, .. } => Some(person_id),
            Self::PeriodLink { period_id } => Some(period_id),
            Self::System { job } => Some(job),
            Self::Unauthenticated | Self::Unknown => None,
        }
    }

    /// Stored as `actor_via`.
    pub fn via(&self) -> Option<&str> {
        match self {
            Self::User { via, .. } | Self::Member { via, .. } => via.as_deref(),
            _ => None,
        }
    }

    pub fn system(job: &str) -> Self {
        Self::System {
            job: job.to_string(),
        }
    }

    /// The actor behind a request's (optional) verified credentials.
    pub fn from_auth_info(auth: Option<&AuthInfo>) -> Self {
        match auth {
            None => Self::Unauthenticated,
            Some(AuthInfo::User {
                id,
                token_id,
                grant_id,
                ..
            }) => Self::User {
                id: id.clone(),
                via: match (grant_id, token_id) {
                    (Some(grant), _) => Some(format!("oauth_grant:{grant}")),
                    (None, Some(token)) => Some(format!("user_token:{token}")),
                    (None, None) => None,
                },
            },
            Some(AuthInfo::Session { id, .. }) => Self::Session { id: id.clone() },
            Some(AuthInfo::ApiToken { id, .. }) => Self::ApiToken { id: id.clone() },
            Some(AuthInfo::PeriodLink { period_id }) => Self::PeriodLink {
                period_id: period_id.clone(),
            },
            Some(AuthInfo::Member {
                person_id,
                grant_id,
                ..
            }) => Self::Member {
                person_id: person_id.clone(),
                via: Some(format!("oauth_grant:{grant_id}")),
            },
        }
    }
}

/// The audit-relevant facts about the request or job a write is made under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditContext {
    pub actor: Actor,
    pub ip: Option<String>,
}

impl AuditContext {
    pub fn new(actor: Actor, ip: Option<String>) -> Self {
        Self { actor, ip }
    }

    /// A background job or CLI invocation: no IP.
    pub fn system(job: &str) -> Self {
        Self::new(Actor::system(job), None)
    }

    /// The context for a request, from its verified credentials (if any) and client IP.
    pub fn for_request(auth: Option<&AuthInfo>, ip: Option<&str>) -> Self {
        Self::new(Actor::from_auth_info(auth), ip.map(str::to_string))
    }
}

tokio::task_local! {
    /// Who the current task is acting for. See the module docs.
    pub static AUDIT_CONTEXT: AuditContext;
}

/// Run `f` with `ctx` as the audit context.
pub async fn scope<F: Future>(ctx: AuditContext, f: F) -> F::Output {
    AUDIT_CONTEXT.scope(ctx, f).await
}

/// Run `f` as the actor behind a request's credentials. The single entry-point helper
/// the HTTP servers, the MCP handler and the tests all use, so they cannot drift.
pub async fn scope_for_request<F: Future>(
    auth: Option<&AuthInfo>,
    ip: Option<&str>,
    f: F,
) -> F::Output {
    scope(AuditContext::for_request(auth, ip), f).await
}

/// The context in scope, or an [`Actor::Unknown`] one (with a warning) when none is.
pub fn current() -> AuditContext {
    AUDIT_CONTEXT.try_with(|c| c.clone()).unwrap_or_else(|_| {
        warn!("audited write made with no AUDIT_CONTEXT in scope; recording the actor as unknown");
        AuditContext::new(Actor::Unknown, None)
    })
}

/// The person ID of the member acting in the context in scope, if a member is, without
/// the warning [`current`] gives when there is no context. Used to keep members from
/// being notified of their own actions.
pub fn current_member_id() -> Option<String> {
    AUDIT_CONTEXT
        .try_with(|c| match &c.actor {
            Actor::Member { person_id, .. } => Some(person_id.clone()),
            _ => None,
        })
        .ok()
        .flatten()
}

/// Just the client IP of the context in scope, without the warning [`current`] gives.
pub fn current_ip() -> Option<String> {
    AUDIT_CONTEXT.try_with(|c| c.ip.clone()).ok().flatten()
}

// ── Field-level diffs ────────────────────────────────────────────────────────

/// An entity's audited fields, in display order. `None` means the field is absent.
#[derive(Clone, Debug, Default, PartialEq)]
struct Fields(Vec<(&'static str, Option<Value>)>);

impl Fields {
    fn set(&mut self, name: &'static str, value: Option<Value>) {
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = value,
            None => self.0.push((name, value)),
        }
    }

    fn with(mut self, name: &'static str, value: Option<Value>) -> Self {
        self.set(name, value);
        self
    }

    fn get(&self, name: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(n, _)| *n == name)
            .and_then(|(_, v)| v.as_ref())
    }
}

/// The fields that differ between `before` and `after`, in `after`'s order (fields only
/// `before` has follow).
fn diff(before: &Fields, after: &Fields) -> Vec<AuditFieldChange> {
    let mut names: Vec<&'static str> = after.0.iter().map(|(n, _)| *n).collect();
    for (name, _) in &before.0 {
        if !names.contains(name) {
            names.push(name);
        }
    }
    names
        .into_iter()
        .filter_map(|name| {
            let (b, a) = (before.get(name), after.get(name));
            (b != a).then(|| AuditFieldChange {
                field: name.to_string(),
                before: b.cloned(),
                after: a.cloned(),
            })
        })
        .collect()
}

/// Everything an entity has, as changes from nothing.
fn creation(after: &Fields) -> Vec<AuditFieldChange> {
    diff(&Fields::default(), after)
}

/// Everything an entity had, as changes to nothing.
fn removal(before: &Fields) -> Vec<AuditFieldChange> {
    diff(before, &Fields::default())
}

fn text(v: &str) -> Option<Value> {
    Some(Value::String(v.to_string()))
}

fn opt_text(v: Option<&str>) -> Option<Value> {
    v.and_then(text)
}

fn num(v: u64) -> Option<Value> {
    Some(json!(v))
}

fn opt_num(v: Option<u64>) -> Option<Value> {
    v.and_then(num)
}

fn flag(v: bool) -> Option<Value> {
    Some(Value::Bool(v))
}

/// A set of strings as a sorted JSON array, or absent when empty (an empty set is not
/// stored, so "no grants" and "grants attribute missing" must not diff).
fn string_set(v: &[String]) -> Option<Value> {
    if v.is_empty() {
        return None;
    }
    let mut sorted = v.to_vec();
    sorted.sort();
    Some(json!(sorted))
}

fn map(v: &serde_json::Map<String, Value>) -> Option<Value> {
    Some(Value::Object(v.clone()))
}

fn redacted() -> Option<Value> {
    text(REDACTED)
}

fn full_name(first: &str, last: &str) -> String {
    format!("{first} {last}").trim().to_string()
}

/// Stored JSON text, parsed so the audit log shows it structured. Text that does not
/// parse is shown as it is.
fn json_text(v: Option<&str>) -> Option<Value> {
    v.map(|s| serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.to_string())))
}

// ── The wrapper ──────────────────────────────────────────────────────────────

/// A [`db::Handler`] that records an [`AuditEntry`] for each successful business write
/// to the handler it wraps. See the module docs.
#[derive(Clone, Debug)]
pub struct AuditingHandler<D: db::Handler> {
    inner: D,
}

/// Everything about a write that is known once it has succeeded.
struct Recorded<'a> {
    entity_type: AuditEntityType,
    entity_id: &'a str,
    action: AuditAction,
    label: Option<String>,
    location_ids: Vec<String>,
    changes: Vec<AuditFieldChange>,
}

impl<D: db::Handler> AuditingHandler<D> {
    pub fn new(inner: D) -> Self {
        Self { inner }
    }

    /// The wrapped handler, for the rare caller that must bypass auditing.
    pub fn inner(&self) -> &D {
        &self.inner
    }

    /// Store the entry for a write that has already succeeded. Never fails: a problem
    /// recording it is logged and swallowed so it cannot undo or mask the write.
    async fn record(&self, write: Recorded<'_>) {
        // An update that changed nothing (an idempotent re-sync, a form saved unedited)
        // leaves nothing worth recording.
        if write.action == AuditAction::Update && write.changes.is_empty() {
            return;
        }
        let ctx = current();
        let mut location_ids: Vec<String> = Vec::new();
        for id in write.location_ids {
            if !id.is_empty() && !location_ids.contains(&id) {
                location_ids.push(id);
            }
        }
        let entry = AuditEntry {
            id: db::new_id(),
            event_id: db::new_id(),
            ts: crate::clock::now_sec(),
            action: write.action,
            entity_type: write.entity_type,
            entity_id: write.entity_id.to_string(),
            entity_label: write.label.filter(|l| !l.is_empty()),
            location_ids,
            actor_kind: ctx.actor.kind().to_string(),
            actor_id: ctx.actor.id().map(str::to_string),
            actor_via: ctx.actor.via().map(str::to_string),
            ip: ctx.ip,
            changes: write.changes,
        };
        if let Err(e) = self.inner.put_audit_entry(&entry).await {
            error!(
                entity_type = entry.entity_type.as_str(),
                entity_id = %entry.entity_id,
                action = entry.action.as_str(),
                "failed to record audit entry (the write itself succeeded): {e}"
            );
        }
    }

    async fn record_create(
        &self,
        entity_type: AuditEntityType,
        entity_id: &str,
        label: Option<String>,
        location_ids: Vec<String>,
        changes: Vec<AuditFieldChange>,
    ) {
        self.record(Recorded {
            entity_type,
            entity_id,
            action: AuditAction::Create,
            label,
            location_ids,
            changes,
        })
        .await;
    }

    /// The "before" state of an entity, or `None` if it is missing *or* could not be read:
    /// a failed read must never stop the write, so it only costs the diff its "before"
    /// side.
    fn before<T>(&self, entity: &str, id: &str, read: db::Result<Option<T>>) -> Option<T> {
        match read {
            Ok(found) => found,
            Err(e) => {
                warn!(
                    "audit: could not read {entity} {id} before writing it, \
                     so its diff will lack the old values: {e}"
                );
                None
            }
        }
    }

    async fn before_user(&self, id: &str) -> Option<User> {
        self.before("user", id, first(self.inner.get_users(&[id]).await))
    }

    async fn before_person(&self, id: &str) -> Option<Person> {
        self.before("person", id, first(self.inner.get_persons(&[id]).await))
    }

    async fn before_period(&self, id: &str) -> Option<Period> {
        self.before("period", id, first(self.inner.get_periods(&[id]).await))
    }

    async fn before_session(&self, id: &str) -> Option<Session> {
        self.before("session", id, first(self.inner.get_sessions(&[id]).await))
    }

    async fn before_location(&self, id: &str) -> Option<Location> {
        self.before("location", id, first(self.inner.get_locations(&[id]).await))
    }

    async fn before_category(&self, id: &str) -> Option<Category> {
        self.before(
            "category",
            id,
            first(self.inner.get_categories(&[id]).await),
        )
    }

    /// A period's label: the member's name, or the guest's.
    async fn period_label(
        &self,
        person_id: Option<&str>,
        guest_name: Option<&str>,
    ) -> Option<String> {
        if let Some(person_id) = person_id {
            if let Some(person) = self.before_person(person_id).await {
                return Some(full_name(&person.first_name, &person.last_name));
            }
            return None;
        }
        guest_name.map(str::to_string)
    }

    async fn record_period_create(&self, period: &Period) {
        let label = self
            .period_label(period.person_id.as_deref(), period.guest_name.as_deref())
            .await;
        self.record_create(
            AuditEntityType::Period,
            &period.id,
            label,
            vec![period.location_id.clone()],
            period_create_changes(period),
        )
        .await;
    }
}

/// `get_*(&[id])` returns `Vec<Option<T>>` aligned with its one id; reduce it to that entry.
fn first<T>(result: db::Result<Vec<Option<T>>>) -> db::Result<Option<T>> {
    result.map(|rows| rows.into_iter().next().flatten())
}

// What each domain's impl (in `audit/<domain>.rs`) audits and what it deliberately
// doesn't. Not audited is bookkeeping that is not a business change, or that is
// high-volume plumbing:
//   * `update_oauth_grant`: token rotation and `last_used_at`.
//   * `update_user_token`: `last_used_at`.
//   * login codes, WebAuthn challenge state and ephemeral state: short-lived
//     scratch records with their own TTL.
//   * the NITC export state machine (`get_or_create_nitc_event_for_day`,
//     `bump_*_version`, `set_*`, `*_synced`, `update_period_nitc_exported`,
//     `clear_period_nitc_participant`): written by the export worker, not by a
//     person, and replayed on every export.
//   * the trophy methods (`write_trophy`, `delete_trophy_notices`): perpetual
//     trophies are worked out from periods, like person `BadgeState`, and the
//     period writes they follow from are audited. Reads pass through.
// The excluded *shapes* of audited methods (`AccessTime`, session `Info`,
// `TouchLastUsed`, `LastSyncTime`) are handled inside those methods.
// `put_audit_entry` itself must of course not recurse into auditing.
impl<D: db::Handler> db::Handler for AuditingHandler<D> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_kinds_and_ids_are_stable() {
        let cases = [
            (
                Actor::User {
                    id: "u".into(),
                    via: None,
                },
                "user",
                Some("u"),
            ),
            (Actor::Session { id: "s".into() }, "session", Some("s")),
            (Actor::ApiToken { id: "t".into() }, "api_token", Some("t")),
            (
                Actor::PeriodLink {
                    period_id: "per".into(),
                },
                "period_link",
                Some("per"),
            ),
            (
                Actor::Member {
                    person_id: "p".into(),
                    via: None,
                },
                "member",
                Some("p"),
            ),
            (Actor::system("cli"), "system", Some("cli")),
            (Actor::Unauthenticated, "unauthenticated", None),
            (Actor::Unknown, "unknown", None),
        ];
        for (actor, kind, id) in cases {
            assert_eq!(actor.kind(), kind);
            assert_eq!(actor.id(), id);
        }
    }

    #[test]
    fn actor_from_auth_info_records_a_member_by_person_and_grant() {
        let member = AuthInfo::Member {
            person_id: "p1".to_string(),
            location_id: "loc".to_string(),
            member_location_ids: vec!["loc".to_string()],
            user_id: Some("u1".to_string()),
            is_super: false,
            user_location_ids: vec![],
            grant_id: "g1".to_string(),
            scope: crate::oauth::DEFAULT_SCOPE.to_string(),
        };
        assert_eq!(
            Actor::from_auth_info(Some(&member)),
            Actor::Member {
                person_id: "p1".into(),
                via: Some("oauth_grant:g1".into()),
            }
        );
    }

    #[test]
    fn actor_from_auth_info_names_how_a_user_came_in() {
        let user = |token_id: Option<&str>, grant_id: Option<&str>| AuthInfo::User {
            id: "u1".to_string(),
            is_super: false,
            location_grants: vec![],
            location_read_only_grants: vec![],
            token_id: token_id.map(str::to_string),
            grant_id: grant_id.map(str::to_string),
        };
        assert_eq!(
            Actor::from_auth_info(Some(&user(None, None))),
            Actor::User {
                id: "u1".into(),
                via: None
            }
        );
        assert_eq!(
            Actor::from_auth_info(Some(&user(Some("tok"), None))).via(),
            Some("user_token:tok")
        );
        assert_eq!(
            Actor::from_auth_info(Some(&user(None, Some("g")))).via(),
            Some("oauth_grant:g")
        );
        // A grant wins: an MCP caller is an OAuth client first.
        assert_eq!(
            Actor::from_auth_info(Some(&user(Some("tok"), Some("g")))).via(),
            Some("oauth_grant:g")
        );
    }

    #[test]
    fn actor_from_auth_info_covers_every_credential() {
        assert_eq!(Actor::from_auth_info(None), Actor::Unauthenticated);
        assert_eq!(
            Actor::from_auth_info(Some(&AuthInfo::Session {
                id: "s".into(),
                location: "loc".into()
            })),
            Actor::Session { id: "s".into() }
        );
        assert_eq!(
            Actor::from_auth_info(Some(&AuthInfo::ApiToken {
                id: "t".into(),
                location_grants: vec![],
                read_only: false
            })),
            Actor::ApiToken { id: "t".into() }
        );
        assert_eq!(
            Actor::from_auth_info(Some(&AuthInfo::PeriodLink {
                period_id: "per".into()
            })),
            Actor::PeriodLink {
                period_id: "per".into()
            }
        );
    }

    #[tokio::test]
    async fn current_is_unknown_without_a_scope_and_the_scoped_context_within_one() {
        assert_eq!(current().actor, Actor::Unknown);
        let ctx = AuditContext::new(Actor::system("job"), Some("198.51.100.1".to_string()));
        let seen = scope(ctx.clone(), async { current() }).await;
        assert_eq!(seen, ctx);
        assert_eq!(current_ip(), None);
    }

    #[tokio::test]
    async fn an_inner_scope_replaces_the_outer_one() {
        let seen = scope(AuditContext::system("outer"), async {
            scope(AuditContext::system("inner"), async { current() }).await
        })
        .await;
        assert_eq!(seen.actor, Actor::system("inner"));
    }

    #[test]
    fn a_change_serialises_without_its_absent_sides_and_round_trips() {
        let created = AuditFieldChange {
            field: "name".into(),
            before: None,
            after: Some(json!("x")),
        };
        assert_eq!(
            serde_json::to_value(&created).unwrap(),
            json!({"field": "name", "after": "x"})
        );
        let back: AuditFieldChange =
            serde_json::from_value(json!({"field": "name", "before": "y"})).unwrap();
        assert_eq!(back.before, Some(json!("y")));
        assert_eq!(back.after, None);
    }

    #[test]
    fn enum_strings_are_stable() {
        assert_eq!(AuditAction::Restore.as_str(), "restore");
        let entity_types = [
            (AuditEntityType::User, "user"),
            (AuditEntityType::Person, "person"),
            (AuditEntityType::Period, "period"),
            (AuditEntityType::Session, "session"),
            (AuditEntityType::ApiToken, "api_token"),
            (AuditEntityType::Location, "location"),
            (AuditEntityType::Category, "category"),
            (AuditEntityType::NitcGroup, "nitc_group"),
            (AuditEntityType::NitcTag, "nitc_tag"),
            (AuditEntityType::UserToken, "user_token"),
            (AuditEntityType::OAuthGrant, "oauth_grant"),
            (AuditEntityType::WebauthnCredential, "webauthn_credential"),
            (AuditEntityType::Task, "task"),
            (AuditEntityType::TaskList, "task_list"),
            (AuditEntityType::Note, "note"),
            (AuditEntityType::NoteFolder, "note_folder"),
            (AuditEntityType::Equipment, "equipment"),
            (AuditEntityType::EquipmentLogEntry, "equipment_log_entry"),
            (
                AuditEntityType::EquipmentReservation,
                "equipment_reservation",
            ),
            (AuditEntityType::OnCallRole, "on_call_role"),
            (AuditEntityType::SharedContact, "shared_contact"),
            (AuditEntityType::MapPin, "map_pin"),
            (AuditEntityType::MapLayer, "map_layer"),
            (AuditEntityType::Calendar, "calendar"),
            (AuditEntityType::CalendarEvent, "calendar_event"),
            (AuditEntityType::LocationShare, "location_share"),
            (AuditEntityType::Asset, "asset"),
            (AuditEntityType::Photo, "photo"),
            (AuditEntityType::Meeting, "meeting"),
            (AuditEntityType::AgendaItem, "agenda_item"),
        ];
        for (entity, name) in entity_types {
            assert_eq!(entity.as_str(), name);
            assert_eq!(AuditEntityType::parse(name), Some(entity));
        }
    }
}

#[cfg(test)]
mod test_support {
    use super::*;

    pub(super) fn person() -> Person {
        Person {
            id: "p1".to_string(),
            location_id: "loc-a".to_string(),
            first_name: "Alice".to_string(),
            last_name: "Anderson".to_string(),
            registration_number: Some("1001".to_string()),
            ses_api_person_id: None,
            email: None,
            mobile: None,
            phones: None,
            preferred_name: None,
            badge_state: None,
            capability_tags: None,
            deleted: None,
            missing_since: None,
            signed_in_reminders_off_at: None,
            badge_emails_off_at: None,
            secondary_location_ids: vec![],
            created_at: Some(1),
            updated_at: Some(1),
        }
    }

    pub(super) fn period() -> Period {
        Period {
            id: "per1".to_string(),
            person_id: Some("p1".to_string()),
            guest_name: None,
            comment: None,
            location_id: "loc-a".to_string(),
            category_id: Some("cat1".to_string()),
            start_time: 1000,
            end_time: Some(2000),
            signed_in_session_id: None,
            signed_out_session_id: None,
            version: 3,
            nitc_event_id: None,
            nitc_participant_id: None,
            nitc_exported_version: None,
            deleted: None,
            created_at: Some(1),
            updated_at: Some(1),
        }
    }

    pub(super) fn session() -> Session {
        Session {
            id: "s1".to_string(),
            name: "Front desk".to_string(),
            location_id: "loc-a".to_string(),
            active: true,
            last_contact: Some(5),
            client_version: None,
            client_info: None,
            client_info_updated_at: None,
            config: serde_json::Map::new(),
            healthcheck_url: None,
            key_fingerprint: None,
            key_expires_at: None,
            key_released_at: None,
            retired_at: None,
            version: 1,
            offline_alert: Default::default(),
            created_at: Some(1),
            updated_at: Some(1),
        }
    }

    pub(super) fn user() -> User {
        User {
            id: "u1".to_string(),
            email: "a@example.com".to_string(),
            is_super: false,
            is_dev: false,
            enabled: true,
            location_grants: vec!["loc-b".to_string(), "loc-a".to_string()],
            location_read_only_grants: vec![],
            access_time: Some(9),
            email_config: serde_json::Map::new(),
            disaggregate_virtual_periods: false,
            created_at: 1,
            updated_at: 1,
        }
    }

    pub(super) fn fields(changes: &[AuditFieldChange]) -> Vec<&str> {
        changes.iter().map(|c| c.field.as_str()).collect()
    }

    pub(super) fn change<'a>(changes: &'a [AuditFieldChange], field: &str) -> &'a AuditFieldChange {
        changes
            .iter()
            .find(|c| c.field == field)
            .unwrap_or_else(|| panic!("no change to {field} in {changes:?}"))
    }
}
