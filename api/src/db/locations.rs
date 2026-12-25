//! Locations: the `location` table, one row per unit. The row type, the write shapes
//! and [`LocationStore`], the slice of the database that stores them.

use super::{HasID, Result};

pub enum LocationUpdateShape<'a> {
    Fields {
        name: &'a str,
        enabled: bool,
        nitc_enabled: Option<u64>,
        /// `None` leaves the current preference untouched.
        nitc_complete_on_export: Option<bool>,
        /// `None` leaves the current preference untouched.
        gamification_enabled: Option<bool>,
        /// `None` leaves the current preference untouched.
        badge_emails_enabled: Option<bool>,
        /// `None` leaves the current preference untouched.
        sign_out_reminders_enabled: Option<bool>,
    },
    LastSyncTime {
        time: u64,
        /// See [`Location::synced_members`].
        synced_members: u64,
    },
    Name {
        name: &'a str,
    },
    /// Written only by location sync. Replaces the SES API details, and the directory
    /// details too when `directory` is `Some`; `None` leaves the stored directory details
    /// alone, for a run whose directory fetch failed. Absent values are removed.
    SesDetails {
        details: &'a LocationSesDetails,
        directory: Option<&'a LocationDirectoryDetails>,
    },
    /// Written only by location sync. The JSON text of the unit's accreditation rows;
    /// `None` (no rows) removes the attribute.
    Accreditations {
        accreditations: Option<&'a str>,
    },
}

pub enum ListLocationsFilter {
    EnabledOnly,
    All,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub nitc_enabled: Option<u64>,
    /// Whether exported NITC events are marked completed in SES. Defaults to true; locations
    /// that want to finish their NITCs themselves opt out.
    pub nitc_complete_on_export: bool,
    /// Whether members of this location earn badges. Defaults to false; a location opts in
    /// once it wants gamification, so the feature can be rolled out unit by unit.
    pub gamification_enabled: bool,
    /// Whether members of this location are emailed when they earn a badge or take a
    /// trophy (`badge_congrats`). Defaults to false: it mails real volunteers, so each
    /// unit opts in.
    pub badge_emails_enabled: bool,
    /// Whether people left signed in at this location are emailed a link to enter their
    /// finish time (`open_period_notice`). Defaults to false, for the same reason.
    pub sign_out_reminders_enabled: bool,
    pub ses_api_headquarters_id: Option<String>,
    pub last_successful_member_sync: Option<u64>,
    /// How many live members linked to SES had this as their primary unit after that sync.
    /// `None` until the first sync to count them.
    pub synced_members: Option<u64>,
    pub ses_details: LocationSesDetails,
    pub directory_details: LocationDirectoryDetails,
    /// The unit's rescue accreditations from the SES API, exactly as stored: JSON text,
    /// `[{"type", "status", "number", "note"}]` sorted by type. `None` for a location
    /// with no rows (every zone, and State Headquarters).
    pub accreditations: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

/// What location sync copies from the SES API's headquarters record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocationSesDetails {
    pub code: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// Our location for the unit's zone, the headquarters' `zone` resolved through its
    /// `ses_api_headquarters_id`. Units only; absent while the zone has no location.
    pub zone_location_id: Option<String>,
}

/// What location sync copies from the location's entity in the SES intranet directory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocationDirectoryDetails {
    /// The directory `Entity` id the location resolved to. Absent when its code matched
    /// no entity, or more than one that its name could not tell apart.
    pub entity_id: Option<String>,
    pub address: Option<LocationAddress>,
    pub postal_address: Option<LocationAddress>,
    pub email: Option<String>,
    pub phone: Option<String>,
}

/// A directory address, split into parts. Every part is optional; `formatted` is the
/// whole address on one line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocationAddress {
    pub line1: Option<String>,
    pub line2: Option<String>,
    pub suburb: Option<String>,
    pub state: Option<String>,
    pub postcode: Option<String>,
    pub formatted: Option<String>,
}

impl HasID for Location {
    fn id(&self) -> &str {
        &self.id
    }
}

/// The `location` table: units. One of the domain traits [`super::Handler`] is made of.
pub trait LocationStore: Sync {
    fn create_location(
        &self,
        name: &str,
        nitc_enabled: Option<u64>,
        ses_api_headquarters_id: Option<&str>,
    ) -> impl Future<Output = Result<Location>> + Send;
    fn get_locations<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> impl Future<Output = Result<Vec<Option<Location>>>> + Send;
    fn list_locations(
        &self,
        filter: ListLocationsFilter,
    ) -> impl Future<Output = Result<Vec<Location>>> + Send;
    fn update_location(
        &self,
        id: &str,
        change: LocationUpdateShape<'_>,
    ) -> impl Future<Output = Result<()>> + Send;
}
