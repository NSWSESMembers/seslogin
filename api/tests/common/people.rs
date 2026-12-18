//! [`FakeDb`]'s members.

use seslogin::db;

use super::{FakeDb, unsupported};

impl db::PersonStore for FakeDb {
    async fn get_persons<T: AsRef<str> + Sync>(
        &self,
        ids: &[T],
    ) -> db::Result<Vec<Option<db::Person>>> {
        let persons = self.persons.lock().unwrap();
        Ok(ids
            .iter()
            .map(|id| persons.get(id.as_ref()).cloned())
            .collect())
    }
    async fn get_person_id_by_registration_number(
        &self,
        registration_number: &str,
    ) -> db::Result<Vec<String>> {
        Ok(self
            .persons
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.registration_number.as_deref() == Some(registration_number))
            .map(|p| p.id.clone())
            .collect())
    }
    async fn get_person_id_by_ses_api_person_id(
        &self,
        _ses_api_person_id: &str,
    ) -> db::Result<Vec<String>> {
        unsupported()
    }
    async fn get_person_ids_by_email(&self, email: &str) -> db::Result<Vec<String>> {
        let key = db::email_key(email);
        Ok(self
            .persons
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.email.as_deref().map(db::email_key) == Some(key.clone()))
            .map(|p| p.id.clone())
            .collect())
    }
    async fn list_people_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> db::Result<Vec<db::Person>> {
        Ok(self
            .persons
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.location_id == location_id)
            .filter(|p| !skip_deleted || p.deleted.is_none())
            .cloned()
            .collect())
    }
    async fn list_members_for_location(
        &self,
        location_id: &str,
        skip_deleted: bool,
    ) -> db::Result<Vec<db::Person>> {
        Ok(self
            .persons
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.is_member_of(location_id))
            .filter(|p| !skip_deleted || p.deleted.is_none())
            .cloned()
            .collect())
    }
    async fn create_person(
        &self,
        location_id: &str,
        first_name: &str,
        last_name: &str,
        registration_number: &str,
    ) -> db::Result<db::Person> {
        let now = seslogin::clock::now_sec();
        let person = db::Person {
            id: seslogin::dynamodb::new_id(),
            location_id: location_id.to_string(),
            first_name: first_name.to_string(),
            last_name: last_name.to_string(),
            registration_number: Some(registration_number.to_string()),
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
            created_at: Some(now),
            updated_at: Some(now),
        };
        self.persons
            .lock()
            .unwrap()
            .insert(person.id.clone(), person.clone());
        Ok(person)
    }
    async fn update_person(&self, id: &str, change: db::PersonUpdateShape<'_>) -> db::Result<()> {
        let mut persons = self.persons.lock().unwrap();
        let person = persons
            .get_mut(id)
            .ok_or_else(|| db::Error::NotFound(id.to_string()))?;
        match change {
            db::PersonUpdateShape::Fields {
                first_name,
                last_name,
                registration_number,
            } => {
                person.first_name = first_name.to_string();
                person.last_name = last_name.to_string();
                person.registration_number = Some(registration_number.to_string());
            }
            db::PersonUpdateShape::Location { location_id } => {
                person.location_id = location_id.to_string();
            }
            db::PersonUpdateShape::Directory {
                email,
                mobile,
                phones,
                preferred_name,
                secondary_location_ids,
            } => {
                person.secondary_location_ids = secondary_location_ids.to_vec();
                person.email = email.map(str::to_string);
                person.mobile = mobile.map(str::to_string);
                person.phones = phones.map(str::to_string);
                person.preferred_name = preferred_name.map(str::to_string);
            }
            db::PersonUpdateShape::Delete => {
                person.deleted = Some(seslogin::clock::now_sec());
            }
            db::PersonUpdateShape::SignedInReminders { off_at } => {
                person.signed_in_reminders_off_at = off_at;
            }
            db::PersonUpdateShape::BadgeEmails { off_at } => {
                person.badge_emails_off_at = off_at;
            }
            db::PersonUpdateShape::BadgeState {
                badge_state,
                expected,
            } => {
                if person.badge_state.as_deref() != expected {
                    return Err(db::Error::Conflict(format!(
                        "Person {id} badge state changed"
                    )));
                }
                person.badge_state = badge_state.map(str::to_string);
            }
            _ => return unsupported(),
        }
        Ok(())
    }
    async fn stamp_person_email_key(&self, _id: &str, _email: &str) -> db::Result<()> {
        unsupported()
    }
    async fn scan_persons(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<db::Person>> {
        unsupported()
    }
    async fn scan_person_units(&self) -> db::Result<Vec<db::PersonUnit>> {
        Ok(self
            .person_units
            .lock()
            .unwrap()
            .values()
            .flatten()
            .cloned()
            .collect())
    }
    async fn list_person_units(&self, person_id: &str) -> db::Result<Vec<db::PersonUnit>> {
        Ok(self
            .person_units
            .lock()
            .unwrap()
            .get(person_id)
            .cloned()
            .unwrap_or_default())
    }
    async fn replace_person_units(
        &self,
        person_id: &str,
        units: &[db::PersonUnit],
    ) -> db::Result<()> {
        self.person_units
            .lock()
            .unwrap()
            .insert(person_id.to_string(), units.to_vec());
        Ok(())
    }
}
