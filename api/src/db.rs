use nanoid::nanoid;
use std::future::Future;
use thiserror::Error;

mod trophies;
pub use trophies::*;
mod login_codes;
pub use login_codes::*;
mod user_tokens;
pub use user_tokens::*;
mod oauth_grants;
pub use oauth_grants::*;
mod passkeys;
pub use passkeys::*;
mod ephemeral_state;
pub use ephemeral_state::*;
mod kiosk_keys;
pub use kiosk_keys::*;
mod periods;
pub use periods::*;
mod people;
pub use people::*;
mod sessions;
pub use sessions::*;
mod locations;
pub use locations::*;
mod users;
pub use users::*;
mod categories;
pub use categories::*;
mod nitc_groups;
pub use nitc_groups::*;
mod nitc_events;
pub use nitc_events::*;
mod api_tokens;
pub use api_tokens::*;
mod audit_log;
pub use audit_log::*;

const NANOID_ALPHABET: [char; 62] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I',
    'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', 'a', 'b',
    'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's', 't', 'u',
    'v', 'w', 'x', 'y', 'z',
];

/// Generate a new unique ID for DB entities. Public so callers that need IDs
/// before the record exists (e.g. `cli id`, for pre-allocating an ID to reuse
/// verbatim across databases) use the exact same scheme rather than a
/// hand-rolled one that could silently drift from it.
///
/// Lives here rather than in `dynamodb.rs` so code that is independent of the AWS
/// implementation (the audit wrapper) can mint IDs too; `dynamodb::new_id` re-exports it.
/// How a person's email is compared when looking them up by it: trimmed and
/// lowercased, since SES and the person typing it may not agree on case. Stored as the
/// person's `email_key`, which backs the `email_key-index`.
pub fn email_key(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn new_id() -> String {
    // https://alex7kom.github.io/nano-nanoid-cc/?alphabet=0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz&size=12&speed=1000&speedUnit=hour
    nanoid!(12, &NANOID_ALPHABET)
}

/// these errors are separated into groups because we want to handle them differently
#[derive(Error, Debug)]
pub enum Error {
    /// returned when a queried record does not exist
    #[error("Record not found: {0}")]
    NotFound(String),
    /// returned when a DB row cannot be deserialized into the expected type
    #[error("Hydration error: {0}")]
    Hydration(String),
    /// this is an unexpected error, probably fine to ignore and retry
    #[error("Infrastructure error: {0}")]
    Infrastructure(String),
    /// returned when a row violates an expected data-integrity invariant
    #[error("Data integrity error: {0}")]
    Integrity(String),
    /// type conversion error ie convert string ID to integer
    #[error("Data type conversion error: {0}")]
    TypeConversion(String),
    /// returned when a conditional write finds the row changed since the caller read it
    /// (a stale expected version, a period already ended, or a member's badge state)
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("Mutation disabled")]
    MutationDisabled,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Collapse the results of a lookup on an attribute that is *expected* to be unique
/// (but not enforced as unique by the data model) down to at most one row. Returns an
/// `Integrity` error if more than one row shares the attribute, so callers that assume
/// uniqueness fail loudly rather than silently picking an arbitrary match. The CLI
/// deliberately bypasses this to print every matching row when debugging duplicates.
pub fn at_most_one<T>(mut matches: Vec<T>, describe: impl FnOnce() -> String) -> Result<Option<T>> {
    if matches.len() > 1 {
        return Err(Error::Integrity(describe()));
    }
    Ok(matches.pop())
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestPaginationRow {
    pub id: String,
    pub group_id: i64,
    pub number: i64,
    pub name: String,
    pub odd: Option<i64>,
    pub even: Option<String>,
    pub mod5: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestPaginationFilter {
    OddOnly,
    EvenOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestPaginationCursor {
    pub number: i64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListTestPaginationPage {
    pub after: Option<TestPaginationCursor>,
    pub before: Option<TestPaginationCursor>,
    pub limit: i32,
    /// true → scan descending (highest number first); false → ascending
    pub descending: bool,
    pub filter: Option<TestPaginationFilter>,
}

pub trait HasID {
    fn id(&self) -> &str;
}

/// Where a table scan left off. Scanning the base table returns a `LastEvaluatedKey`
/// of just the primary key, and every scannable table here is hash-keyed on `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanCursor {
    pub last_id: String,
}

/// One page of a table scan.
///
/// Rows are hydrated independently: an `Err` — always [`Error::Hydration`], naming the
/// offending row — is one bad record, not a failed page, so a scan can survey a table
/// end to end and report every problem it finds.
///
/// **`rows` being empty does not mean the scan is finished.** DynamoDB's `Limit` counts
/// items *examined*, and a page can come back empty while more remain. Only
/// `next == None` ends the walk.
#[derive(Debug)]
pub struct ScanPage<T> {
    pub rows: Vec<Result<T>>,
    pub next: Option<ScanCursor>,
}

// ── Audit log ────────────────────────────────────────────────────────────────

/// `Sync` is required so a `&impl Handler` (including the erased handle returned by
/// [`crate::app::HasDb::db`]) can be held across `.await` inside the `Send` futures the
/// GraphQL/Poem stack builds. Both implementors (`dynamodb::Handler`, `mockdb::Handler`)
/// are already `Sync`.
///
/// # Domain traits
///
/// A domain's tables live in their own trait, which `Handler` has as a supertrait, so
/// the domain's row types, its DynamoDB code, its auditing and its test fake each sit
/// in one file of their own instead of in the middle of five very long ones:
///
/// | Domain | Trait | File name |
/// |---|---|---|
/// | Perpetual trophies | [`TrophyStore`] | `trophies.rs` |
/// | Email login codes | [`LoginCodeStore`] | `login_codes.rs` |
/// | User tokens | [`UserTokenStore`] | `user_tokens.rs` |
/// | OAuth grants | [`OAuthGrantStore`] | `oauth_grants.rs` |
/// | WebAuthn passkeys and challenge state | [`PasskeyStore`] | `passkeys.rs` |
/// | Generic ephemeral state | [`EphemeralStateStore`] | `ephemeral_state.rs` |
/// | Kiosk device keys | [`KioskKeyStore`] | `kiosk_keys.rs` |
/// | Attendance periods | [`PeriodStore`] | `periods.rs` |
/// | Members and their unit assignments | [`PersonStore`] | `people.rs` |
/// | Kiosk sessions | [`SessionStore`] | `sessions.rs` |
/// | Locations (units) | [`LocationStore`] | `locations.rs` |
/// | Users | [`UserStore`] | `users.rs` |
/// | Activity categories | [`CategoryStore`] | `categories.rs` |
/// | NITC groups and tags | [`NitcGroupStore`] | `nitc_groups.rs` |
/// | NITC events and their export to Beacon | [`NitcEventStore`] | `nitc_events.rs` |
/// | API tokens | [`ApiTokenStore`] | `api_tokens.rs` |
/// | The audit log | [`AuditLogStore`] | `audit_log.rs` |
///
/// The file of that name under `db/` holds the row types and the trait; the ones under
/// `dynamodb/`, `audit/`, `mockdb/` and `tests/common/` hold each implementation.
///
/// Every method declared directly on `Handler` below predates the split and moves out
/// the same way, a domain at a time. **A new table gets a domain trait, not more
/// methods here.** A caller needs the domain trait in scope beside `Handler`
/// (`use crate::db::{Handler, TrophyStore}`), including through
/// [`crate::app::HasDb::db`]: supertrait methods are not found on its opaque return
/// type otherwise. Code that needs just one domain can ask for just that,
/// `D: db::TrophyStore`.
///
/// Domain traits have no default methods either, so `AuditingHandler` still fails to
/// compile until a new write is classified as audited or passed through.
pub trait Handler:
    Sync
    + TrophyStore
    + LoginCodeStore
    + UserTokenStore
    + OAuthGrantStore
    + PasskeyStore
    + EphemeralStateStore
    + KioskKeyStore
    + PeriodStore
    + PersonStore
    + SessionStore
    + LocationStore
    + UserStore
    + CategoryStore
    + NitcGroupStore
    + NitcEventStore
    + ApiTokenStore
    + AuditLogStore
{
    fn list_test_pagination(
        &self,
        page: ListTestPaginationPage,
    ) -> impl Future<Output = Result<Vec<TestPaginationRow>>> + Send;

    // ── NITC export ──────────────────────────────────────────────────────────

    // ── Table scans ──────────────────────────────────────────────────────────
    //
    // Every other read here goes through an index, which means it can only return rows
    // whose index key attribute is present and well-formed. That is exactly the wrong
    // property for auditing data integrity: a person with a malformed `location_id` is
    // absent from `location_id-index`, and a soft-deleted period has neither
    // `location_open` nor `location_live`, so no query reaches either. These scans read
    // the base table, so they see every row regardless of what its index keys look like.
    //
    // Scans are expensive and eventually consistent. `person` and `period` in
    // particular are the largest tables in the system, so callers should treat walking
    // them as a deliberate, occasional operation rather than a routine one.

    /// The only way to enumerate user tokens: `user_token` has no secondary
    /// index, so there is no lookup by `user_id` or anything else.
    fn scan_user_tokens(
        &self,
        cursor: Option<ScanCursor>,
        limit: i32,
    ) -> impl Future<Output = Result<ScanPage<UserToken>>> + Send;

    // ── Audit log ─────────────────────────────────────────────────────────────
}

#[cfg(test)]
mod tests {
    use super::{Person, Session, audit_sk, email_key, parse_audit_cursor};

    #[test]
    fn an_email_key_ignores_case_and_surrounding_space() {
        assert_eq!(
            email_key("  Alice.Anderson@Example.COM "),
            "alice.anderson@example.com"
        );
        assert_eq!(email_key("bob@example.com"), "bob@example.com");
    }

    #[test]
    fn an_audit_sk_is_a_valid_cursor_that_carries_its_id() {
        let sk = audit_sk(1_700_000_000, "Ab3dEf6hIj9k");
        assert_eq!(sk, "1700000000#Ab3dEf6hIj9k");
        assert_eq!(parse_audit_cursor(&sk), Some("Ab3dEf6hIj9k"));
        // Small timestamps are padded so lexical order stays time order.
        assert_eq!(audit_sk(5, "x"), "0000000005#x");
        assert!(audit_sk(9, "x") < audit_sk(10, "x"));
    }

    #[test]
    fn audit_cursors_that_are_not_an_sk_are_rejected() {
        for bad in [
            "",
            "#",
            "1700000000",
            "1700000000#",
            "#abc",
            "17x0#abc",
            "1700000000#a#b",
            "1700000000#a b",
            "1700000000#a/b",
            "-1#abc",
        ] {
            assert_eq!(parse_audit_cursor(bad), None, "{bad:?}");
        }
        assert_eq!(parse_audit_cursor(&format!("1#{}", "a".repeat(65))), None);
    }

    fn session(active: bool, key_released_at: Option<u64>) -> Session {
        Session {
            id: "s1".to_string(),
            name: "Front Desk".to_string(),
            location_id: "loc-a".to_string(),
            active,
            last_contact: Some(1_700_000_000),
            client_version: None,
            client_info: None,
            client_info_updated_at: None,
            config: serde_json::Map::new(),
            healthcheck_url: None,
            key_fingerprint: None,
            key_expires_at: None,
            key_released_at,
            retired_at: None,
            version: 1,
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn a_normal_kiosk_is_live() {
        assert!(session(true, None).is_live());
    }

    #[test]
    fn a_soft_deleted_kiosk_is_not_live() {
        assert!(!session(false, None).is_live());
    }

    #[test]
    fn a_kiosk_whose_key_was_released_is_not_live_despite_keeping_active() {
        // The whole point of `key_released_at`: the record keeps `active` so it stays in
        // `active-location_id-index` and remains listed, but it must authenticate
        // nothing and count as no kiosk.
        let leftover = session(true, Some(1_700_000_100));
        assert!(leftover.active);
        assert!(!leftover.is_live());
    }

    fn member(primary: &str, secondary: &[&str]) -> Person {
        Person {
            id: "p1".into(),
            location_id: primary.into(),
            first_name: "First".into(),
            last_name: "Last".into(),
            registration_number: None,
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
            secondary_location_ids: secondary.iter().map(|s| s.to_string()).collect(),
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn a_member_belongs_to_their_primary_unit_and_their_secondary_units() {
        let p = member("primary", &["a", "b"]);
        assert_eq!(p.member_location_ids(), vec!["primary", "a", "b"]);
        assert!(p.is_member_of("primary"));
        assert!(p.is_member_of("b"));
        assert!(!p.is_member_of("c"));
        assert_eq!(
            member("primary", &[]).member_location_ids(),
            vec!["primary"]
        );
    }

    #[test]
    fn a_primary_unit_also_in_the_secondary_set_is_listed_once() {
        // Member sync moved their primary unit to `a` since directory sync last wrote the set.
        let p = member("a", &["a", "b"]);
        assert_eq!(p.member_location_ids(), vec!["a", "b"]);
    }
}
