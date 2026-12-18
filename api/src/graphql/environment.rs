//! Build and deployment information.

use crate::app::App;
use crate::app::HasDb;
use async_graphql::Object;
use async_graphql::SimpleObject;
use std::marker::PhantomData;

/// Build and deployment information about the API server.
#[derive(SimpleObject, Clone, Debug)]
pub struct Environment {
    /// Git commit the API server was built from, or "dev" for local builds.
    pub git_rev: String,
    /// Whether the server is using the production database tables.
    pub is_prod_db: bool,
}

/// `QueryRoot`'s fields for this module.
pub struct EnvironmentQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> EnvironmentQuery<A> {
    /// Build and deployment information about this API server.
    ///
    /// Deliberately unauthenticated — the only root field that is. The home page is
    /// public and has no credentials to query with, but still needs to warn operators
    /// when the server is pointed at a non-production database. Both values are safe to
    /// expose: the repository is public, and `isProdDb` is a boolean rather than the raw
    /// `DB_PREFIX`.
    async fn environment(&self) -> Environment {
        Environment {
            git_rev: crate::environment::GIT_REV.to_string(),
            is_prod_db: crate::environment::is_prod_db(),
        }
    }
}
