use async_graphql::MergedObject;
use std::sync::Arc;

use crate::app::{App, HasDb, HasMail, HasQueues, HasRealtime};

use super::api_tokens::ApiTokensMutation;
use super::categories::CategoriesMutation;
use super::feedback::FeedbackMutation;
use super::kiosk_enrollment::KioskEnrollmentMutation;
use super::kiosk_scan::KioskScanMutation;
use super::locations::LocationsMutation;
use super::login::LoginMutation;
use super::member_settings::MemberSettingsMutation;
use super::nitc_groups::NitcGroupsMutation;
use super::oauth_grants::OAuthGrantsMutation;
use super::passkeys::PasskeysMutation;
use super::people::PeopleMutation;
use super::periods::PeriodsMutation;
use super::self_sign_in::SelfSignInMutation;
use super::sessions::SessionsMutation;
use super::tally_passkeys::TallyPasskeysMutation;
use super::tally_sign_in::TallySignInMutation;
use super::tally_sign_ins::TallySignInsMutation;
use super::users::UsersMutation;

// Merged in two levels for the reason given in `query.rs`. Not doc comments, as there.

#[derive(MergedObject)]
pub struct MutationRoot<A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static>(
    MembersMutation<A>,
    KiosksMutation<A>,
    AccountMutation<A>,
    MemberSelfServiceMutation<A>,
);

// Members, and what they and their units do.
#[derive(MergedObject)]
struct MembersMutation<A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static>(
    LocationsMutation<A>,
    PeopleMutation<A>,
    PeriodsMutation<A>,
    CategoriesMutation<A>,
    NitcGroupsMutation<A>,
);

// Kiosks: set-up, and signing in and out at one.
#[derive(MergedObject)]
struct KiosksMutation<A: App + HasDb + HasQueues + HasRealtime + Send + Sync + 'static>(
    KioskEnrollmentMutation<A>,
    KioskScanMutation<A>,
    SessionsMutation<A>,
);

// Signing in, the caller's own account, and user administration.
#[derive(MergedObject)]
struct AccountMutation<A: App + HasDb + HasMail + Send + Sync + 'static>(
    ApiTokensMutation<A>,
    FeedbackMutation<A>,
    LoginMutation<A>,
    OAuthGrantsMutation<A>,
    PasskeysMutation<A>,
    UsersMutation<A>,
);

// What members do for themselves: Tally and the member settings page.
#[derive(MergedObject)]
struct MemberSelfServiceMutation<
    A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static,
>(
    MemberSettingsMutation<A>,
    SelfSignInMutation<A>,
    TallyPasskeysMutation<A>,
    TallySignInMutation<A>,
    TallySignInsMutation<A>,
);

impl<A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync> MutationRoot<A> {
    pub fn new(app: Arc<A>) -> Self {
        Self(
            MembersMutation(
                LocationsMutation { app: app.clone() },
                PeopleMutation { app: app.clone() },
                PeriodsMutation { app: app.clone() },
                CategoriesMutation { app: app.clone() },
                NitcGroupsMutation { app: app.clone() },
            ),
            KiosksMutation(
                KioskEnrollmentMutation { app: app.clone() },
                KioskScanMutation { app: app.clone() },
                SessionsMutation { app: app.clone() },
            ),
            AccountMutation(
                ApiTokensMutation { app: app.clone() },
                FeedbackMutation { app: app.clone() },
                LoginMutation { app: app.clone() },
                OAuthGrantsMutation { app: app.clone() },
                PasskeysMutation { app: app.clone() },
                UsersMutation { app: app.clone() },
            ),
            MemberSelfServiceMutation(
                MemberSettingsMutation { app: app.clone() },
                SelfSignInMutation { app: app.clone() },
                TallyPasskeysMutation { app: app.clone() },
                TallySignInMutation { app: app.clone() },
                TallySignInsMutation { app: app.clone() },
            ),
        )
    }
}
