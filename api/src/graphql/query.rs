use async_graphql::MergedObject;
use std::marker::PhantomData;

use crate::app::{App, HasDb, HasRealtime};

use super::api_tokens::ApiTokensQuery;
use super::audit_log::AuditLogQuery;
use super::categories::CategoriesQuery;
use super::environment::EnvironmentQuery;
use super::feedback::FeedbackQuery;
use super::kiosk_enrollment::KioskEnrollmentQuery;
use super::locations::LocationsQuery;
use super::member_settings::MemberSettingsQuery;
use super::nitc_groups::NitcGroupsQuery;
use super::oauth_grants::OAuthGrantsQuery;
use super::people::PeopleQuery;
use super::periods::PeriodsQuery;
use super::self_sign_in::SelfSignInQuery;
use super::ses_reference::SesReferenceQuery;
use super::sessions::SessionsQuery;
use super::tally::TallyQuery;
use super::tally_sign_in::TallySignInQuery;
use super::users::UsersQuery;

// `QueryRoot` merges each module's root fields into one type. It does so in two levels
// because every object merged into the same level nests its resolver future one deeper,
// and one flat list of them all exceeds rustc's default recursion limit in every crate
// that builds the schema. Group names never reach the schema.
//
// These are not doc comments: one on `QueryRoot` would become its schema description.

#[derive(MergedObject)]
pub struct QueryRoot<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    MembersQuery<A>,
    KiosksQuery<A>,
    AdminQuery<A>,
    AccountQuery<A>,
    MemberSelfServiceQuery<A>,
);

// Members, and what they and their units do.
#[derive(MergedObject)]
struct MembersQuery<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    LocationsQuery<A>,
    PeopleQuery<A>,
    PeriodsQuery<A>,
    CategoriesQuery<A>,
);

// Kiosks and their set-up.
#[derive(MergedObject)]
struct KiosksQuery<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    KioskEnrollmentQuery<A>,
    SessionsQuery<A>,
);

// Site administration and the NITC export's reference data.
#[derive(MergedObject)]
struct AdminQuery<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    ApiTokensQuery<A>,
    AuditLogQuery<A>,
    NitcGroupsQuery<A>,
    SesReferenceQuery<A>,
);

// The caller's own account, and the site itself.
#[derive(MergedObject)]
struct AccountQuery<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    EnvironmentQuery<A>,
    FeedbackQuery<A>,
    OAuthGrantsQuery<A>,
    UsersQuery<A>,
);

// What members do for themselves: Tally and the member settings page.
#[derive(MergedObject)]
struct MemberSelfServiceQuery<A: App + HasDb + HasRealtime + Send + Sync + 'static>(
    MemberSettingsQuery<A>,
    SelfSignInQuery<A>,
    TallyQuery<A>,
    TallySignInQuery<A>,
);

impl<A: App + HasDb + HasRealtime + Send + Sync> QueryRoot<A> {
    pub fn new() -> Self {
        Self(
            MembersQuery(
                LocationsQuery(PhantomData),
                PeopleQuery(PhantomData),
                PeriodsQuery(PhantomData),
                CategoriesQuery(PhantomData),
            ),
            KiosksQuery(
                KioskEnrollmentQuery(PhantomData),
                SessionsQuery(PhantomData),
            ),
            AdminQuery(
                ApiTokensQuery(PhantomData),
                AuditLogQuery(PhantomData),
                NitcGroupsQuery(PhantomData),
                SesReferenceQuery(PhantomData),
            ),
            AccountQuery(
                EnvironmentQuery(PhantomData),
                FeedbackQuery(PhantomData),
                OAuthGrantsQuery(PhantomData),
                UsersQuery(PhantomData),
            ),
            MemberSelfServiceQuery(
                MemberSettingsQuery(PhantomData),
                SelfSignInQuery(PhantomData),
                TallyQuery(PhantomData),
                TallySignInQuery(PhantomData),
            ),
        )
    }
}

impl<A: App + HasDb + HasRealtime + Send + Sync> Default for QueryRoot<A> {
    fn default() -> Self {
        Self::new()
    }
}
