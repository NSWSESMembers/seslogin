//! The admin help form, which files a Toolbox ticket.

use super::auth::{AuthGuard, AuthRequirement};
use crate::app::App;
use crate::app::HasDb;
use async_graphql::Object;
use std::marker::PhantomData;

/// `QueryRoot`'s fields for this module.
pub struct FeedbackQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> FeedbackQuery<A> {
    /// Whether `submitFeedback` can send anything: Toolbox is configured on this
    /// server (`TOOLBOX_GRAPHQL_URL` and `TOOLBOX_API_TOKEN`). The help page
    /// checks this before showing its form, so nobody types a message only to
    /// have it refused.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn feedback_available(&self) -> bool {
        crate::toolbox::Config::from_env().is_some()
    }
}
