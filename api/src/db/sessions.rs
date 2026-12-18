//! Kiosk sessions: the `session` table, one row per kiosk. The row type, the write
//! shapes and [`SessionStore`], the slice of the database that stores them.

use super::{HasID, Result, ScanCursor, ScanPage};

pub enum ListSessionsQuery {
    ByLocation(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub location_id: String,
    /// False once the session has been soft-deleted (the `active` marker removed).
    pub active: bool,
    pub last_contact: Option<u64>,
    pub client_version: Option<String>,
    /// What the client last told us about itself (build channel, origin, device). `None`
    /// for a kiosk that has never reported — every field within is independently optional.
    pub client_info: Option<crate::client_info::ClientInfo>,
    /// When `client_info` was last written, as Unix seconds. Distinct from `last_contact`:
    /// the two move together today, but a snapshot that stops being refreshed while the
    /// kiosk keeps checking in is exactly the anomaly worth being able to see.
    pub client_info_updated_at: Option<u64>,
    pub config: serde_json::Map<String, serde_json::Value>,
    pub healthcheck_url: Option<String>,
    /// Hex SHA-256 of the SPKI DER of the kiosk's enrolled ECDSA P-256 public key: which
    /// key this session holds. The key itself is on that key's `kiosk_key` row. Omitted
    /// (never written as Null) when absent, as every optional attribute is.
    pub key_fingerprint: Option<String>,
    /// Unix seconds after which the enrolled key no longer authenticates; extended on
    /// each verified request. A kiosk offline past this must re-enroll.
    pub key_expires_at: Option<u64>,
    /// Unix seconds at which this session's key was released so its device could enroll
    /// into a new session (see [`SessionUpdateShape::ReleaseKey`]). Set on such a
    /// leftover, which can never come back online.
    ///
    /// Deliberately not a soft delete: the record keeps its `active` marker so it stays
    /// listed at its own location, showing the admins there that the kiosk was replaced
    /// rather than silently vanishing. It authenticates nothing —
    /// [`is_live`](Self::is_live) is the test every caller that means "a working kiosk"
    /// must use.
    pub key_released_at: Option<u64>,
    /// Unix seconds at which the daily retirement job hid this session, having found it
    /// unusable for longer than its grace period (see [`crate::session_retire`] and
    /// [`SessionUpdateShape::Retire`]). Such a row is soft-deleted like an admin delete —
    /// no `active`, no key, no code — and this stamp is what tells the two apart. The row
    /// itself stays, so its id still resolves to its name and location.
    pub retired_at: Option<u64>,
    /// Bumped by every [`update_session`](SessionStore::update_session) that changes what
    /// the kiosk shows or whether it can authenticate (`Fields`, `ReleaseKey`,
    /// `Delete`, `Retire`), so a kiosk can tell a stale realtime message or refetch from a fresh
    /// one. Heartbeats (`Info`) and reactivation (`ExtendKey`) leave it alone. A row
    /// written before this existed reads as 0, so its first bump (to 1) still counts
    /// as newer.
    pub version: u64,
    /// Who is emailed when this kiosk goes offline, and after how long (see
    /// [`crate::offline_alert`]). Set only by [`SessionUpdateShape::OfflineAlert`].
    pub offline_alert: OfflineAlert,
    pub created_at: Option<u64>,
    pub updated_at: Option<u64>,
}

/// A kiosk's offline alert settings, as its unit's Admins chose them. All three are
/// omitted from the row when unset, so a kiosk that was never configured reads as
/// `OfflineAlert::default()`: off, no threshold, nobody.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OfflineAlert {
    /// Off by default: some kiosks are switched off between uses. Stored as
    /// `offline_alert_enabled` (BOOL, omitted when false).
    pub enabled: bool,
    /// How long after `last_contact` the kiosk counts as offline, as chosen. `None`
    /// means the default for the kiosk's environment. The worker never trusts this
    /// alone: [`crate::offline_alert::effective_after_secs`] raises it to the minimum
    /// for wherever the kiosk runs now. Stored as `offline_alert_after_secs` (N).
    pub after_secs: Option<u64>,
    /// The users to email, by id, sorted and without repeats. Whether each still
    /// qualifies is checked when an email is due, never assumed from this list.
    /// Stored as `offline_alert_user_ids` (SS, omitted when empty).
    pub user_ids: Vec<String>,
    /// The worker's own bookkeeping, never set from GraphQL: the `last_contact` it last
    /// sent an offline alert about, so each outage is alerted once. A newer
    /// `last_contact` means the kiosk is back. Written only by
    /// [`SessionUpdateShape::OfflineAlerted`] and cleared only by
    /// [`SessionUpdateShape::OfflineAlertCleared`]; changing the settings leaves it
    /// alone. Stored as `offline_alerted_last_contact` (N).
    pub alerted_last_contact: Option<u64>,
}

impl Session {
    /// Whether this record is a working kiosk: not soft-deleted, and not left over from a
    /// re-enrollment of its device. An expired kiosk still counts — it can be reactivated
    /// or re-enrolled, so it is dormant rather than finished.
    pub fn is_live(&self) -> bool {
        self.active && self.key_released_at.is_none()
    }
}

/// Parameters for enrolling a public key onto a new session (the QR/public-key flow).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionKeyParams<'a> {
    /// Base64 (standard) SPKI DER of the ECDSA P-256 public key.
    pub public_key: &'a str,
    /// Hex SHA-256 of the SPKI DER.
    pub fingerprint: &'a str,
    /// Unix seconds at which the key initially expires.
    pub expires_at: u64,
}

/// Bind a scanned device's key to a session, as one atomic write
/// ([`SessionStore::bind_session_key`]): use up the device's request in its `kiosk_key` row
/// and bind the row to the target, release the key from the session the row was bound
/// to, and create a new session or move an existing one onto it. Either all of it
/// happens or none of it does.
///
/// The `kiosk_key` row decides: the request and
/// the previous holder both come from it, read strongly consistent, so two binds of
/// one device can't both succeed and no holder is missed by a lagging index.
#[derive(Clone, Copy, Debug)]
pub struct SessionKeyBind<'a> {
    pub now: u64,
    pub key: SessionKeyParams<'a>,
    /// The `kiosk_key` row's [`version`](super::KioskKey::version) as read. The write fails
    /// unless the row is still at it and still asking to be set up at `now`.
    pub key_version: u64,
    /// The session the row was bound to, as read, when it isn't the target and still
    /// holds the key. Released (as [`SessionUpdateShape::ReleaseKey`] does), and the
    /// write fails unless it still holds the key at the version read.
    pub release: Option<&'a Session>,
    pub target: SessionKeyTarget<'a>,
}

#[derive(Clone, Copy, Debug)]
pub enum SessionKeyTarget<'a> {
    /// Create a session holding the key.
    New {
        location_id: &'a str,
        name: &'a str,
        config: &'a serde_json::Map<String, serde_json::Value>,
        healthcheck_url: Option<&'a str>,
    },
    /// Move this session, as read, onto the key: an admin replacing a kiosk's computer,
    /// so it keeps its name, location and config. Clears `key_released_at`. The write
    /// fails unless it is still `active` at the version read.
    Existing(&'a Session),
}

/// What [`SessionStore::bind_session_key`] wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionKeyBound {
    /// The session now holding the key, as written.
    pub session: Session,
    /// (id, version after) of the session the key was released from, if any.
    pub released: Option<(String, u64)>,
}

/// Which part of a [`SessionKeyBind`] had changed since it was read, so nothing was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKeyBindConflict {
    /// The device's request is gone or expired, or its `kiosk_key` row changed: someone
    /// else set the device up, or it left its QR code screen.
    Enrollment,
    /// The session to release no longer holds the key at the version read.
    Holder,
    /// The existing session was deleted or changed, or its old key's row is now bound
    /// to another session.
    Target,
}

impl HasID for Session {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionUpdateShape<'a> {
    Fields {
        name: &'a str,
        config: &'a serde_json::Map<String, serde_json::Value>,
        healthcheck_url: Option<&'a str>,
    },
    Info {
        client_version: Option<&'a str>,
        /// The client's latest self-description. `Some` is an authoritative snapshot —
        /// fields it leaves empty are removed from the record, so a kiosk that stops
        /// reporting one doesn't leave a stale value behind. `None` means the client
        /// reported nothing at all, and the stored snapshot is left exactly as it was.
        client_info: Option<&'a crate::client_info::ClientInfo>,
        /// When set, also bump `key_expires_at` to this value (the sliding 14-day
        /// window for key-enrolled sessions). Written in the same update as the
        /// throttled `last_contact` refresh, so it costs no extra write.
        extend_key_expires_at: Option<u64>,
    },
    /// Set `key_expires_at` outright (kiosk reactivation). Deliberately leaves
    /// `last_contact` alone, so the admin status dot keeps telling the truth and the
    /// throttle in `auth::touch_session` stays open for the kiosk's redeeming request.
    ///
    /// Fails with [`Error::NotFound`](super::Error::NotFound) unless the row still holds `fingerprint`, so a
    /// reactivation can't extend a key that moved to another computer meanwhile.
    ExtendKey {
        expires_at: u64,
        fingerprint: &'a str,
    },
    /// Drop the key fields from a session that is *not* being deleted, freeing its
    /// key so the same device can enroll into a fresh session,
    /// and stamp `key_released_at` to mark the leftover. Deliberately leaves `active`
    /// alone — that is what holds the record in `active-location_id-index` — so it stays
    /// visible to its own location's admins, who can tidy it up.
    ///
    /// Fails with [`Error::NotFound`](super::Error::NotFound) if the row no longer holds `fingerprint`, meaning
    /// the enrollment it was read for has been overtaken.
    ReleaseKey {
        fingerprint: &'a str,
    },
    Delete,
    /// Replace the kiosk's [`OfflineAlert`] settings. Fails with
    /// [`Error::NotFound`](super::Error::NotFound) unless the session is still `active`.
    /// Doesn't bump `version`: the kiosk never sees these.
    OfflineAlert {
        enabled: bool,
        after_secs: Option<u64>,
        /// Sorted and without repeats.
        user_ids: &'a [String],
    },
    /// The offline alert worker's record that it alerted on this `last_contact`: set
    /// only while the session is still `active`, still at that `last_contact` and not
    /// already alerted, else [`Error::NotFound`](super::Error::NotFound). So a kiosk that
    /// checked in since it was read is never recorded as offline. Not audited, and
    /// touches neither `updated_at` nor `version`.
    OfflineAlerted {
        last_contact: u64,
    },
    /// Clear the record [`Self::OfflineAlerted`] made, only while it still holds
    /// `last_contact`, else [`Error::NotFound`](super::Error::NotFound). Likewise not
    /// audited.
    OfflineAlertCleared {
        last_contact: u64,
    },
    /// Hide a session that has been unusable for longer than its grace period (see
    /// [`crate::session_retire`]): remove `active`, so it leaves `active-location_id-index`,
    /// clear any leftover `code` and key fields, and stamp `retired_at`.
    ///
    /// Conditional on the session still being in the state it was planned from, with
    /// the timestamp that `reason` names still before `unusable_before`. A kiosk that
    /// came back, or was reactivated, in the meantime has moved that timestamp on, so
    /// the write fails with [`Error::NotFound`](super::Error::NotFound) rather than retiring a working kiosk.
    Retire {
        reason: RetireReason,
        unusable_before: u64,
    },
}

/// Why a session is being retired, which also names the attribute that dates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RetireReason {
    /// Its key was handed to a new session enrolled from the same device. Dated by
    /// `key_released_at`.
    KeyReleased,
    /// Its key lapsed after two weeks without contact and nobody reactivated it. Dated
    /// by `key_expires_at`.
    KeyExpired,
    /// A legacy kiosk with no key, whose session JWT has lapsed. Dated by
    /// `last_contact`, which no JWT outlives by more than its 14-day lifetime.
    LegacyIdle,
}

impl RetireReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeyReleased => "key released",
            Self::KeyExpired => "key expired",
            Self::LegacyIdle => "legacy idle",
        }
    }
}

/// The `session` table: kiosks. One of the domain traits [`super::Handler`] is made of.
pub trait SessionStore: Sync {
    fn get_sessions<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<Session>>>> + Send;
    /// One session, strongly consistent, so kiosk sign-in sees a key the moment it is
    /// bound. [`get_sessions`](Self::get_sessions)
    /// is eventually consistent.
    fn get_session_consistent(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<Session>>> + Send;
    fn list_sessions(
        &self,
        query: ListSessionsQuery,
    ) -> impl Future<Output = Result<Vec<Session>>> + Send;
    fn create_session(
        &self,
        location_id: &str,
        name: &str,
        config: &serde_json::Map<String, serde_json::Value>,
        healthcheck_url: Option<&str>,
        key: SessionKeyParams<'_>,
    ) -> impl Future<Output = Result<Session>> + Send;
    /// Returns the session's new [`version`](Session::version) for the shapes that bump
    /// it (`Fields`, `ReleaseKey`, `Delete`, `Retire`), `None` for those that don't.
    ///
    /// `ReleaseKey`, `Delete` and `Retire` give up the session's key: in the same
    /// transaction they delete its `kiosk_key` row, if that is bound to this session.
    /// A missing session is [`Error::NotFound`](super::Error::NotFound).
    fn update_session(
        &self,
        id: &str,
        change: SessionUpdateShape<'_>,
    ) -> impl Future<Output = Result<Option<u64>>> + Send;
    /// See [`SessionKeyBind`]. The inner `Err` names what had changed since it was read;
    /// nothing is written then. A concurrent transaction on the same rows is
    /// [`Error::Conflict`](super::Error::Conflict).
    fn bind_session_key(
        &self,
        bind: SessionKeyBind<'_>,
    ) -> impl Future<Output = Result<std::result::Result<SessionKeyBound, SessionKeyBindConflict>>> + Send;
    /// Unlike `list_sessions`, this reaches soft-deleted sessions — they have no
    /// `active` attribute, so they are absent from `active-location_id-index`.
    fn scan_sessions(
        &self,
        cursor: Option<ScanCursor>,
        limit: i32,
    ) -> impl Future<Output = Result<ScanPage<Session>>> + Send;
}
