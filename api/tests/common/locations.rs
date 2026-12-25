//! [`FakeDb`]'s locations.

use std::sync::atomic::Ordering;

use seslogin::db::{self, Location};

use super::{FakeDb, unsupported};

impl db::LocationStore for FakeDb {
    async fn create_location(
        &self,
        name: &str,
        nitc_enabled: Option<u64>,
        ses_api_headquarters_id: Option<&str>,
    ) -> db::Result<db::Location> {
        let id = seslogin::dynamodb::new_id();
        let location = Location {
            id: id.clone(),
            name: name.to_string(),
            enabled: true,
            nitc_enabled,
            nitc_complete_on_export: true,
            gamification_enabled: false,
            badge_emails_enabled: false,
            sign_out_reminders_enabled: false,
            ses_api_headquarters_id: ses_api_headquarters_id.map(str::to_string),
            last_successful_member_sync: None,
            synced_members: None,
            ses_details: Default::default(),
            directory_details: Default::default(),
            accreditations: None,
            created_at: seslogin::clock::now_sec(),
            updated_at: seslogin::clock::now_sec(),
        };
        self.locations.lock().unwrap().insert(id, location.clone());
        Ok(location)
    }
    async fn get_locations<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::Location>>> {
        self.get_locations_calls.fetch_add(1, Ordering::Relaxed);
        let locations = self.locations.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| locations.get(id.as_ref()).cloned())
            .collect())
    }
    async fn list_locations(
        &self,
        filter: db::ListLocationsFilter,
    ) -> db::Result<Vec<db::Location>> {
        let enabled_only = matches!(filter, db::ListLocationsFilter::EnabledOnly);
        Ok(self
            .locations
            .lock()
            .unwrap()
            .values()
            .filter(|l| l.enabled || !enabled_only)
            .cloned()
            .collect())
    }
    async fn update_location(
        &self,
        id: &str,
        change: db::LocationUpdateShape<'_>,
    ) -> db::Result<()> {
        let mut locations = self.locations.lock().unwrap();
        let location = locations
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        match change {
            db::LocationUpdateShape::Fields {
                name,
                enabled,
                nitc_enabled,
                nitc_complete_on_export,
                gamification_enabled,
                badge_emails_enabled,
                sign_out_reminders_enabled,
            } => {
                location.name = name.to_string();
                location.enabled = enabled;
                location.nitc_enabled = nitc_enabled;
                if let Some(complete) = nitc_complete_on_export {
                    location.nitc_complete_on_export = complete;
                }
                if let Some(gamification) = gamification_enabled {
                    location.gamification_enabled = gamification;
                }
                if let Some(badge_emails) = badge_emails_enabled {
                    location.badge_emails_enabled = badge_emails;
                }
                if let Some(reminders) = sign_out_reminders_enabled {
                    location.sign_out_reminders_enabled = reminders;
                }
            }
            _ => return unsupported(),
        }
        Ok(())
    }
}
