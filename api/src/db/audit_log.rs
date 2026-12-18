//! The audit log: the `audit_log` table, one item per location an audited write touched
//! (see SCHEMA.md). The entry types, the query shapes and [`AuditLogStore`], the slice
//! of the database that stores them.

use serde::{Deserialize, Serialize};

use super::Result;

/// What an audited write did to its entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditAction {
    Create,
    Update,
    Delete,
    Restore,
}

impl AuditAction {
    /// Stable string stored in the `action` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Restore => "restore",
        }
    }

    /// Inverse of [`AuditAction::as_str`].
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "create" => Self::Create,
            "update" => Self::Update,
            "delete" => Self::Delete,
            "restore" => Self::Restore,
            _ => return None,
        })
    }
}

/// Which kind of record an audit entry is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditEntityType {
    User,
    Person,
    Period,
    Session,
    ApiToken,
    Location,
    Category,
    NitcGroup,
    NitcTag,
    UserToken,
    OAuthGrant,
    WebauthnCredential,
    Task,
    TaskList,
    Note,
    NoteFolder,
    Equipment,
    EquipmentLogEntry,
    EquipmentReservation,
    OnCallRole,
    SharedContact,
    MapPin,
    MapLayer,
    Calendar,
    CalendarEvent,
    LocationShare,
    Asset,
    Photo,
    Meeting,
    AgendaItem,
}

impl AuditEntityType {
    /// Inverse of [`AuditEntityType::as_str`].
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "user" => Self::User,
            "person" => Self::Person,
            "period" => Self::Period,
            "session" => Self::Session,
            "api_token" => Self::ApiToken,
            "location" => Self::Location,
            "category" => Self::Category,
            "nitc_group" => Self::NitcGroup,
            "nitc_tag" => Self::NitcTag,
            "user_token" => Self::UserToken,
            "oauth_grant" => Self::OAuthGrant,
            "webauthn_credential" => Self::WebauthnCredential,
            "task" => Self::Task,
            "task_list" => Self::TaskList,
            "on_call_role" => Self::OnCallRole,
            "shared_contact" => Self::SharedContact,
            "note" => Self::Note,
            "note_folder" => Self::NoteFolder,
            "equipment" => Self::Equipment,
            "equipment_log_entry" => Self::EquipmentLogEntry,
            "equipment_reservation" => Self::EquipmentReservation,
            "map_pin" => Self::MapPin,
            "map_layer" => Self::MapLayer,
            "calendar" => Self::Calendar,
            "calendar_event" => Self::CalendarEvent,
            "location_share" => Self::LocationShare,
            "asset" => Self::Asset,
            "photo" => Self::Photo,
            "meeting" => Self::Meeting,
            "agenda_item" => Self::AgendaItem,
            _ => return None,
        })
    }

    /// Stable string stored in the `entity_type` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Person => "person",
            Self::Period => "period",
            Self::Session => "session",
            Self::ApiToken => "api_token",
            Self::Location => "location",
            Self::Category => "category",
            Self::NitcGroup => "nitc_group",
            Self::NitcTag => "nitc_tag",
            Self::UserToken => "user_token",
            Self::OAuthGrant => "oauth_grant",
            Self::WebauthnCredential => "webauthn_credential",
            Self::OnCallRole => "on_call_role",
            Self::SharedContact => "shared_contact",
            Self::Task => "task",
            Self::TaskList => "task_list",
            Self::Note => "note",
            Self::NoteFolder => "note_folder",
            Self::Equipment => "equipment",
            Self::EquipmentLogEntry => "equipment_log_entry",
            Self::EquipmentReservation => "equipment_reservation",
            Self::MapPin => "map_pin",
            Self::MapLayer => "map_layer",
            Self::Calendar => "calendar",
            Self::CalendarEvent => "calendar_event",
            Self::LocationShare => "location_share",
            Self::Asset => "asset",
            Self::Photo => "photo",
            Self::Meeting => "meeting",
            Self::AgendaItem => "agenda_item",
        }
    }
}

/// One field of an entity that an audited write changed. `None` means the field was
/// absent on that side (so a create has `before: None` throughout). Secrets are never
/// carried here — the audit wrapper substitutes the string `"[redacted]"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditFieldChange {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<serde_json::Value>,
}

/// One recorded business write. A write that touches several locations is stored as one
/// table item per location, all sharing `event_id`; see SCHEMA.md's `audit_log` section.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    /// Unique per stored item. The DB implementation mints one per item it writes, so
    /// this is only the id of the entry as built; `event_id` is what groups items.
    pub id: String,
    pub event_id: String,
    /// Unix seconds when the write happened.
    pub ts: u64,
    pub action: AuditAction,
    pub entity_type: AuditEntityType,
    pub entity_id: String,
    /// Human-readable name of the entity at the time (e.g. a person's full name).
    pub entity_label: Option<String>,
    /// Every location the write affected. Empty for global entities (users, categories…).
    pub location_ids: Vec<String>,
    /// See [`crate::audit::Actor::kind`].
    pub actor_kind: String,
    pub actor_id: Option<String>,
    pub actor_via: Option<String>,
    pub ip: Option<String>,
    pub changes: Vec<AuditFieldChange>,
}

impl AuditEntry {
    /// The entry's sort key in the audit indexes; see [`audit_sk`].
    pub fn sk(&self) -> String {
        audit_sk(self.ts, &self.id)
    }
}

/// The `sk` of an `audit_log` item: `ts` (Unix seconds) zero-padded to 10 digits, `#`,
/// then the item `id`. Lexical order is time order, and the `id` makes it unique. It is
/// also the paging cursor — the `id` it carries is the table's hash key, so a cursor holds
/// everything DynamoDB needs for an `ExclusiveStartKey`.
pub fn audit_sk(ts: u64, id: &str) -> String {
    format!("{ts:010}#{id}")
}

/// Check that `cursor` has the shape of an [`audit_sk`] and return the item `id` inside
/// it, or `None` for anything else. Callers treat `None` as a bad request: a cursor comes
/// from the client, and a malformed one must not reach the database.
pub fn parse_audit_cursor(cursor: &str) -> Option<&str> {
    let (ts, id) = cursor.split_once('#')?;
    let id_ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    (!ts.is_empty() && ts.len() <= 20 && ts.chars().all(|c| c.is_ascii_digit()) && id_ok)
        .then_some(id)
}

/// Which slice of the audit log to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditScope {
    /// Items for one location (`location_id-sk-index`). A write that touched several
    /// locations has an item in each, so it shows up in every one of their views.
    Location(String),
    /// Every event once, including those of global entities (`scope-sk-index`).
    All,
}

/// A page of the audit log, in the order `descending` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListAuditEntriesPage {
    /// Only entries strictly after this cursor (an [`audit_sk`]) in the page's order.
    /// Reading backwards is the same query with `descending` flipped: the caller asks
    /// for the entries after the cursor in the opposite order, nearest first.
    pub after: Option<String>,
    /// How many entries to return at most; callers fetch `page_size + 1` to learn
    /// whether there is another page.
    pub limit: i32,
    /// Newest first when true.
    pub descending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListAuditEntriesQuery {
    pub scope: AuditScope,
    /// Only entries about one of these kinds of record. Empty means every kind.
    pub entity_types: Vec<AuditEntityType>,
    pub page: ListAuditEntriesPage,
}

/// The `audit_log` table: who changed what. One of the domain traits [`super::Handler`] is made
/// of.
pub trait AuditLogStore: Sync {
    /// Append an entry to the `audit_log` table. Callers go through
    /// [`crate::audit::AuditingHandler`], which builds entries for business writes and
    /// treats a failure here as non-fatal; nothing else should call this directly.
    fn put_audit_entry(&self, entry: &AuditEntry) -> impl Future<Output = Result<()>> + Send;
    /// One page of the audit log. Each returned entry is a single table item: its
    /// `location_ids` holds that item's location (empty for a global entity), not every
    /// location the event touched. A row that cannot be read is logged and skipped
    /// rather than failing the page. An `after` cursor that is not an [`audit_sk`] is an
    /// error; validate with [`parse_audit_cursor`] first to report it as a user error.
    fn list_audit_entries(
        &self,
        query: ListAuditEntriesQuery,
    ) -> impl Future<Output = Result<Vec<AuditEntry>>> + Send;
}
