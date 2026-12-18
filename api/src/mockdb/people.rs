use crate::db::{self, Person};

use super::Handler;

impl db::PersonStore for Handler {
    async fn get_persons<T: AsRef<str> + Sync>(
        &self,
        _ids: &[T],
    ) -> db::Result<Vec<Option<Person>>> {
        Self::unsupported()
    }
    async fn get_person_id_by_registration_number(
        &self,
        _registration_number: &str,
    ) -> db::Result<Vec<String>> {
        Self::unsupported()
    }
    async fn get_person_id_by_ses_api_person_id(
        &self,
        _ses_api_person_id: &str,
    ) -> db::Result<Vec<String>> {
        Self::unsupported()
    }
    async fn get_person_ids_by_email(&self, _email: &str) -> db::Result<Vec<String>> {
        Self::unsupported()
    }
    async fn list_people_for_location(
        &self,
        _location_id: &str,
        _skip_deleted: bool,
    ) -> db::Result<Vec<Person>> {
        Self::unsupported()
    }
    async fn list_members_for_location(
        &self,
        _location_id: &str,
        _skip_deleted: bool,
    ) -> db::Result<Vec<Person>> {
        Self::unsupported()
    }
    async fn create_person(
        &self,
        _location_id: &str,
        _first_name: &str,
        _last_name: &str,
        _registration_number: &str,
    ) -> db::Result<Person> {
        Self::unsupported()
    }
    async fn update_person(&self, _id: &str, _change: db::PersonUpdateShape<'_>) -> db::Result<()> {
        Self::unsupported()
    }
    async fn stamp_person_email_key(&self, _id: &str, _email: &str) -> db::Result<()> {
        Self::unsupported()
    }
    async fn scan_person_units(&self) -> db::Result<Vec<db::PersonUnit>> {
        Self::unsupported()
    }
    async fn list_person_units(&self, _person_id: &str) -> db::Result<Vec<db::PersonUnit>> {
        Self::unsupported()
    }
    async fn replace_person_units(
        &self,
        _person_id: &str,
        _units: &[db::PersonUnit],
    ) -> db::Result<()> {
        Self::unsupported()
    }
    async fn scan_persons(
        &self,
        _cursor: Option<db::ScanCursor>,
        _limit: i32,
    ) -> db::Result<db::ScanPage<Person>> {
        Self::unsupported()
    }
}
