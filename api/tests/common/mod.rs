//! Shared test double for integration tests that need a real, executable
//! `db::Handler` — `mockdb::Handler` fails every call by design (see its own
//! docs), so it can't stand in for a database. This is a tiny in-memory
//! `Handler` covering exactly the tables the integration tests touch
//! (users, `ephemeral_state`, `oauth_grant`, `user_token`, `api_token`). Everything else panics if
//! called, the same as `mockdb::Handler`'s `unsupported()` — nothing under
//! test should ever reach them.
//!
//! Included via `mod common;` (the `tests/common/mod.rs` path convention)
//! rather than as its own `tests/*.rs` file, so it doesn't become its own
//! test binary.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use seslogin::app::{self, MyApp};
use seslogin::db::{self, EphemeralState, Location, OAuthGrant, User};
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime;
use seslogin::server_secret::ServerSecret;

mod ephemeral_state;
mod kiosk_keys;

mod login_codes;
mod oauth_grants;
#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) mod passkey;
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
mod sessions;
mod test_pagination;
mod trophies;
mod user_tokens;
mod users;

/// A tiny in-memory `db::Handler` covering only what the token endpoint
/// touches: users (read + `AccessTime` touch), `ephemeral_state`, and
/// `oauth_grant` — plus enough of sessions for the session mutations. Every
/// other method panics — see the module docs.
#[derive(Default)]
pub(crate) struct FakeDb {
    pub(crate) users: Mutex<HashMap<String, User>>,
    pub(crate) ephemeral_state: Mutex<HashMap<String, EphemeralState>>,
    pub(crate) webauthn_states: Mutex<HashMap<String, db::WebauthnState>>,
    pub(crate) oauth_grants: Mutex<HashMap<String, OAuthGrant>>,
    pub(crate) locations: Mutex<HashMap<String, Location>>,
    /// How many times `get_locations` was called, for tests that a list's lookups are batched.
    pub(crate) get_locations_calls: AtomicUsize,
    pub(crate) sessions: Mutex<HashMap<String, db::Session>>,
    pub(crate) kiosk_keys: Mutex<HashMap<String, db::KioskKey>>,
    pub(crate) persons: Mutex<HashMap<String, db::Person>>,
    pub(crate) periods: Mutex<HashMap<String, db::Period>>,
    /// Which period listing each call used, in order: `"location"` or `"person"`.
    pub(crate) period_lists: Mutex<Vec<&'static str>>,
    pub(crate) categories: Mutex<HashMap<String, db::Category>>,
    pub(crate) api_tokens: Mutex<HashMap<String, db::ApiToken>>,
    pub(crate) nitc_groups: Mutex<HashMap<String, db::NitcGroup>>,
    pub(crate) nitc_tags: Mutex<Vec<db::NitcTag>>,
    pub(crate) nitc_events: Mutex<HashMap<String, db::NitcEvent>>,
    /// How many times NITC groups were fetched by id, singly or in a batch.
    pub(crate) get_nitc_group_calls: AtomicUsize,
    /// How many times `list_nitc_tags` was called.
    pub(crate) list_nitc_tags_calls: AtomicUsize,
    /// Every entry `put_audit_entry` was given, in order. See [`FakeDb::audit_entries`].
    pub(crate) audit_log: Mutex<Vec<db::AuditEntry>>,
    /// Makes `put_audit_entry` fail, like the audit table not existing yet.
    pub(crate) fail_audit_writes: AtomicBool,
    pub(crate) user_tokens: Mutex<HashMap<String, db::UserToken>>,
    /// Login codes, by email (the `login_code` table's key).
    pub(crate) login_codes: Mutex<HashMap<String, db::LoginCode>>,
    pub(crate) webauthn_credentials: Mutex<HashMap<String, db::WebauthnCredential>>,
    /// How many more reads of a passkey or its challenge work before they start to
    /// fail, or `None` for no limit.
    pub(crate) passkey_reads_left: Mutex<Option<usize>>,
    /// `person_unit` rows by person id.
    pub(crate) person_units: Mutex<HashMap<String, Vec<db::PersonUnit>>>,
    /// Trophy holder rows, by (location, trophy).
    pub(crate) trophy_holders: Mutex<HashMap<(String, String), db::TrophyHolder>>,
    /// Finished trophy reigns, in the order they were written.
    pub(crate) trophy_reigns: Mutex<Vec<db::TrophyReign>>,
    /// Trophy notices not yet shown.
    pub(crate) trophy_notices: Mutex<Vec<db::TrophyNotice>>,
    pub(crate) metrics: Mutex<FakeMetrics>,
}

#[derive(Default)]
pub(crate) struct FakeMetrics {
    /// The batches already added.
    pub(crate) tokens: HashSet<String>,
    pub(crate) series: BTreeMap<(String, BTreeMap<String, String>), db::MetricRow>,
    /// When each member was last active.
    pub(crate) members: BTreeMap<String, u64>,
}

impl FakeDb {
    /// The audit entries recorded so far.
    #[allow(dead_code)] // see `seed_super_user`'s doc comment
    pub(crate) fn audit_entries(&self) -> Vec<db::AuditEntry> {
        self.audit_log.lock().unwrap().clone()
    }

    /// Give the recorded entries distinct, increasing timestamps (`base`, `base + 10`, …) in
    /// the order they were written. Real mutations stamp the wall clock, so several in one
    /// test share a second and would otherwise sort by their random ids.
    #[allow(dead_code)] // see `seed_super_user`'s doc comment
    pub(crate) fn restamp_audit_entries(&self, base: u64) {
        for (i, entry) in self.audit_log.lock().unwrap().iter_mut().enumerate() {
            entry.ts = base + 10 * i as u64;
        }
    }
}

pub(crate) fn unsupported<T>() -> db::Result<T> {
    Err(db::Error::Infrastructure(
        "FakeDb operation not implemented — this test shouldn't reach it".to_string(),
    ))
}

impl db::Handler for FakeDb {}

#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) fn fake_app()
-> MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler> {
    let key = ServerSecret::new("test-secret");
    app::new(
        FakeDb::default(),
        key,
        0,
        mockqueue::Handler::new(),
        mockmail::Handler::new(),
        mockrealtime::Handler::new("test"),
    )
}

pub(crate) fn seed_user(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    id: &str,
    enabled: bool,
) {
    app.db.users.lock().unwrap().insert(
        id.to_string(),
        User {
            id: id.to_string(),
            email: format!("{id}@example.com"),
            is_super: false,
            is_dev: false,
            enabled,
            location_grants: vec![],
            location_read_only_grants: vec![],
            access_time: None,
            email_config: serde_json::Map::new(),
            disaggregate_virtual_periods: false,
            created_at: 0,
            updated_at: 0,
        },
    );
}

/// Insert a [`Location`] directly, for tests of the MCP `list_locations` tool
/// and of `create_user`/`update_user`'s `locationGrants` validation (which
/// looks locations up by id via `get_locations`).
#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) fn seed_location(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    id: &str,
    name: &str,
) {
    app.db.locations.lock().unwrap().insert(
        id.to_string(),
        Location {
            id: id.to_string(),
            name: name.to_string(),
            enabled: true,
            nitc_enabled: None,
            nitc_complete_on_export: true,
            gamification_enabled: false,
            badge_emails_enabled: false,
            sign_out_reminders_enabled: false,
            ses_api_headquarters_id: None,
            last_successful_member_sync: None,
            synced_members: None,
            ses_details: Default::default(),
            directory_details: Default::default(),
            accreditations: None,
            created_at: 0,
            updated_at: 0,
        },
    );
}

/// Insert a [`db::Person`] directly. `ses_api_person_id` set means member sync owns them.
#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) fn seed_person(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    id: &str,
    location_id: &str,
    first_name: &str,
    last_name: &str,
    member_number: &str,
    ses_api_person_id: Option<&str>,
) {
    app.db.persons.lock().unwrap().insert(
        id.to_string(),
        db::Person {
            id: id.to_string(),
            location_id: location_id.to_string(),
            first_name: first_name.to_string(),
            last_name: last_name.to_string(),
            registration_number: Some(member_number.to_string()),
            ses_api_person_id: ses_api_person_id.map(str::to_string),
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
            created_at: Some(1_760_000_000),
            updated_at: Some(1_760_000_000),
        },
    );
}

/// Like [`seed_user`], but a super user — for tests of the super-user-may-act-
/// on-others'-records paths (e.g. revoking or listing another user's OAuth
/// grants).
///
/// `#[allow(dead_code)]`: this module is compiled fresh into every test
/// binary that includes it (`mod common;`), and not every one uses every
/// helper — `cargo test`'s dead-code lint is per binary.
#[allow(dead_code)]
pub(crate) fn seed_super_user(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    id: &str,
    enabled: bool,
) {
    seed_user(app, id, enabled);
    app.db
        .users
        .lock()
        .unwrap()
        .get_mut(id)
        .expect("seed_user just inserted this user")
        .is_super = true;
}

/// Insert an [`OAuthGrant`] directly, bypassing the token endpoint — for
/// tests that only care about the "connected apps" list/revoke GraphQL
/// fields, not the OAuth flow that produces a grant.
#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) fn seed_grant(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    id: &str,
    user_id: &str,
    client_name: &str,
    created_at: u64,
) -> OAuthGrant {
    let grant = OAuthGrant {
        id: id.to_string(),
        user_id: Some(user_id.to_string()),
        person_id: None,
        client_id: "test-client-id".to_string(),
        client_name: client_name.to_string(),
        redirect_uri: "https://claude.ai/callback".to_string(),
        resource: "https://example.com/mcp".to_string(),
        scope: "seslogin".to_string(),
        access_token_hash: "access-hash".to_string(),
        access_expires_at: created_at + 3600,
        refresh_token_hash: "refresh-hash".to_string(),
        refresh_expires_at: created_at + 30 * 24 * 60 * 60,
        expires_at: created_at + 90 * 24 * 60 * 60,
        created_at,
        last_used_at: None,
    };
    app.db
        .oauth_grants
        .lock()
        .unwrap()
        .insert(id.to_string(), grant.clone());
    grant
}

/// Insert a [`db::Category`] directly.
#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) fn seed_category(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    id: &str,
    name: &str,
    enabled: bool,
) {
    app.db.categories.lock().unwrap().insert(
        id.to_string(),
        db::Category {
            id: id.to_string(),
            name: name.to_string(),
            enabled,
            is_virtual: false,
            nitc_participant_type: None,
            nitc_group_id: None,
            group_name: None,
            short_name: None,
            icon: None,
            created_at: 0,
            updated_at: 0,
        },
    );
}

/// Insert a [`db::Period`] directly: a member's (`person_id`) or a guest's (`guest_name`),
/// open when `end_time` is `None`.
#[allow(dead_code)] // see `seed_super_user`'s doc comment
pub(crate) fn seed_period(
    app: &MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>,
    period: db::Period,
) {
    app.db
        .periods
        .lock()
        .unwrap()
        .insert(period.id.clone(), period);
}
