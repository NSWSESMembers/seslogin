//! Members: the `person` table, one row per member, and `person_unit`, one row per
//! directory entity a member is assigned to. The row types, the write shapes and
//! [`PersonStore`], the slice of the database that stores them.

use super::{HasID, Result, ScanCursor, ScanPage};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Person {
    pub id: String,
    pub location_id: String,
    pub first_name: String,
    pub last_name: String,
    pub registration_number: Option<String>,
    pub ses_api_person_id: Option<String>,
    pub email: Option<String>,
    /// The member's first Australian mobile number from the SES directory, E.164.
    pub mobile: Option<String>,
    /// Every distinct phone number the SES directory lists for the member, exactly as
    /// stored: JSON text, `[{"number", "types": [..]}]`, the mobile first.
    pub phones: Option<String>,
    /// The SES directory's preferred name, when set. Stored, not yet displayed.
    pub preferred_name: Option<String>,
    /// Badge counters and awards, exactly as stored: the JSON text `badges::read_state`
    /// parses. Kept unparsed so that loading a person can never fail on it, and so a
    /// badge write can be made conditional on it being unchanged since it was read.
    /// `None` for a member who has never been evaluated, and for every member of a
    /// location that has not opted into gamification.
    pub badge_state: Option<String>,
    /// The member's SES capability tags (qualifications), exactly as stored: JSON text,
    /// `[{"id", "name", "description"}]` sorted by id. Written only by member sync;
    /// `None` when SES lists none.
    pub capability_tags: Option<String>,
    pub deleted: Option<u64>,
    /// Unix seconds at which member sync first observed this person missing from their
    /// location's SES payload. Cleared by any sync that sees them again, and on
    /// soft-delete — so a marker only ever exists on a live row. Once it is older than
    /// the configured grace window the person is soft-deleted.
    pub missing_since: Option<u64>,
    /// Unix seconds at which the member turned off "still signed in" reminder emails
    /// on their member settings page (`member_settings`), or `None` while they get
    /// them. Written only by `PersonUpdateShape::SignedInReminders`.
    pub signed_in_reminders_off_at: Option<u64>,
    /// Unix seconds at which the member turned off badge congratulations emails
    /// (`badge_congrats`) on their member settings page, or `None` while they get them.
    /// Written only by `PersonUpdateShape::BadgeEmails`.
    pub badge_emails_off_at: Option<u64>,
    /// The other units the member is a volunteer at, by location id, sorted: those of
    /// their `person_unit` rows that are one of our locations and carry a Volunteer
    /// assignment (`membership_type`), less `location_id` as it stood when written.
    /// Written only by directory sync (`PersonUpdateShape::Directory`); empty when there
    /// are none. Read it through [`Person::member_location_ids`] or
    /// [`Person::is_member_of`], which add the primary unit: member sync can move
    /// `location_id` between directory syncs, so this set may name the primary unit too.
    pub secondary_location_ids: Vec<String>,
    pub created_at: Option<u64>,
    pub updated_at: Option<u64>,
}

impl HasID for Person {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Person {
    /// Every unit the member is a member of: their primary unit (`location_id`) first,
    /// then their [secondary units](Person::secondary_location_ids), without repeats.
    pub fn member_location_ids(&self) -> Vec<&str> {
        let mut ids = vec![self.location_id.as_str()];
        for id in &self.secondary_location_ids {
            if !ids.contains(&id.as_str()) {
                ids.push(id);
            }
        }
        ids
    }

    /// Whether the member is a member of `location_id`: it is their primary unit or one of
    /// their secondary units.
    pub fn is_member_of(&self, location_id: &str) -> bool {
        self.location_id == location_id
            || self.secondary_location_ids.iter().any(|l| l == location_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonUpdateShape<'a> {
    Fields {
        first_name: &'a str,
        last_name: &'a str,
        registration_number: &'a str,
    },
    Location {
        location_id: &'a str,
    },
    SesApiPersonId {
        ses_api_person_id: Option<&'a str>,
    },
    /// Written only by directory sync: replaces all five directory fields, removing
    /// each one that is `None` (or, for `secondary_location_ids`, empty).
    Directory {
        email: Option<&'a str>,
        mobile: Option<&'a str>,
        phones: Option<&'a str>,
        preferred_name: Option<&'a str>,
        secondary_location_ids: &'a [String],
    },
    /// Replaces the capability tags JSON text; `None` removes it.
    CapabilityTags {
        capability_tags: Option<&'a str>,
    },
    /// `Some` stamps the missing marker, `None` removes it.
    MissingSince {
        missing_since: Option<u64>,
    },
    /// The member's own choice on their settings page: `Some` (when) turns off
    /// "still signed in" reminder emails, `None` turns them back on.
    SignedInReminders {
        off_at: Option<u64>,
    },
    /// The member's own choice on their settings page: `Some` (when) turns off badge
    /// congratulations emails, `None` turns them back on.
    BadgeEmails {
        off_at: Option<u64>,
    },
    /// Replaces the whole badge state, but only if the stored state is still exactly
    /// `expected` (`None`: there is none), failing with [`Error::Conflict`](super::Error::Conflict) otherwise, so
    /// two writers racing on one member cannot overwrite each other's awards.
    /// `badge_state: None` removes the attribute, so a member who has earned nothing
    /// carries no badge data at all.
    BadgeState {
        badge_state: Option<&'a str>,
        expected: Option<&'a str>,
    },
    Undelete,
    Delete,
}

/// One SES directory entity (a unit, cluster, team, section, ...) a member is assigned
/// to, with everything they hold there. Written only by directory sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PersonUnit {
    pub person_id: String,
    /// The directory `EntityId`.
    pub entity_id: String,
    /// The location this entity is, when it is one of ours.
    pub location_id: Option<String>,
    pub entity_name: Option<String>,
    pub entity_code: Option<String>,
    /// The zone the directory files the assignment under.
    pub zone: Option<String>,
    /// The Volunteer assignment's detail (Member, Probationary, Life, ...). `None` for a
    /// staff-only row.
    pub membership_type: Option<String>,
    pub ranks: Vec<String>,
    pub roles: Vec<String>,
    pub positions: Vec<String>,
    /// Whether `location_id` is the member's primary (`Person.location_id`) location.
    pub is_primary: bool,
    pub updated_at: Option<u64>,
}

impl PersonUnit {
    /// Equal in everything directory sync writes, ignoring `updated_at`.
    pub fn same_content(&self, other: &PersonUnit) -> bool {
        PersonUnit {
            updated_at: None,
            ..self.clone()
        } == PersonUnit {
            updated_at: None,
            ..other.clone()
        }
    }
}

/// The `person` and `person_unit` tables: members, and the directory entities they are
/// assigned to. One of the domain traits [`super::Handler`] is made of.
pub trait PersonStore: Sync {
    fn get_persons<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<Person>>>> + Send;
    /// Returns the IDs of every person with this registration number. Expected to be at
    /// most one; returns multiple only when the uniqueness invariant has been violated.
    fn get_person_id_by_registration_number(
        &self,
        registration_number: &str,
    ) -> impl Future<Output = Result<Vec<String>>> + Send;
    /// Returns the IDs of every person with this SES API person ID. Expected to be at
    /// most one; returns multiple only when the uniqueness invariant has been violated.
    fn get_person_id_by_ses_api_person_id(
        &self,
        ses_api_person_id: &str,
    ) -> impl Future<Output = Result<Vec<String>>> + Send;
    /// Returns the IDs of every person whose email matches, compared by [`email_key`](super::email_key).
    /// Several people may share an address (a family's, say), and soft-deleted people
    /// are included: the caller decides what either means.
    fn get_person_ids_by_email(
        &self,
        email: &str,
    ) -> impl Future<Output = Result<Vec<String>>> + Send;
    /// The people whose PRIMARY unit (`Person.location_id`) is this location, and no one else.
    ///
    /// This is the roster member sync reconciles against SES, so it must stay primary-only:
    /// a secondary member is absent from this unit's SES payload, and listing them here
    /// would have the absence pass mark and then soft-delete them. For an admin-facing
    /// listing of who belongs to a unit use `list_members_for_location`.
    fn list_people_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> impl Future<Output = Result<Vec<Person>>> + Send;
    /// Every member of this location: those whose primary unit it is (as
    /// `list_people_for_location`) plus those who hold a Volunteer assignment here
    /// (`Person::is_member_of`, driven by `secondary_location_ids`), each once.
    ///
    /// For admin-facing listings and counts. Not for member sync: see
    /// `list_people_for_location`.
    fn list_members_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> impl Future<Output = Result<Vec<Person>>> + Send;
    fn create_person(
        &self,
        location_id: &str,
        first_name: &str,
        last_name: &str,
        registration_number: &str,
    ) -> impl Future<Output = Result<Person>> + Send;
    fn update_person(
        &self,
        id: &str,
        change: PersonUpdateShape<'_>,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Write the person's `email_key` (see [`email_key`](super::email_key)) from `email`, provided their
    /// email is still exactly `email`; [`Error::NotFound`](super::Error::NotFound) otherwise. Changes nothing
    /// else. `update_person`'s `Email` shape writes the key itself; this backfills rows
    /// written before the key existed.
    fn stamp_person_email_key(
        &self,
        id: &str,
        email: &str,
    ) -> impl Future<Output = Result<()>> + Send;
    fn scan_persons(
        &self,
        cursor: Option<ScanCursor>,
        limit: i32,
    ) -> impl Future<Output = Result<ScanPage<Person>>> + Send;
    /// Every `person_unit` row (about 12k). Directory sync reads the table once a run.
    fn scan_person_units(&self) -> impl Future<Output = Result<Vec<PersonUnit>>> + Send;
    /// A member's `person_unit` rows, by entity id.
    fn list_person_units(
        &self,
        person_id: &str,
    ) -> impl Future<Output = Result<Vec<PersonUnit>>> + Send;
    /// Make a member's `person_unit` rows exactly `units` (every one of which must carry
    /// this `person_id`): rows not in it are deleted, and rows that are new or differ
    /// are written. An empty `units` removes them all.
    fn replace_person_units(
        &self,
        person_id: &str,
        units: &[PersonUnit],
    ) -> impl Future<Output = Result<()>> + Send;
}
