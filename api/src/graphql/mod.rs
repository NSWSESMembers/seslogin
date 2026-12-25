use async_graphql::ID;
use async_graphql::dataloader::DataLoader;
use async_graphql::extensions::{
    Extension, ExtensionContext, ExtensionFactory, NextResolve, ResolveInfo,
};
use async_graphql::{
    EmptySubscription, QueryPathSegment, Schema, ServerError, ServerResult, Value,
};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::app::App;
use crate::app::HasDb;
use crate::app::HasMail;
use crate::app::HasQueues;
use crate::app::HasRealtime;
use crate::auth::AuthInfo;
use crate::request_metrics;
use crate::telemetry::{self, OperationKind};

pub mod api_tokens;
pub mod audit_log;
pub mod auth;
pub mod categories;
pub mod dashboard;
pub mod dataloader;
pub mod environment;
pub mod error;
#[cfg(debug_assertions)]
pub mod error_injection;
mod events;
pub mod feedback;
mod kiosk_badges;
pub mod kiosk_enrollment;
pub mod kiosk_scan;
pub mod locations;
pub mod login;
pub mod member_settings;
pub mod mutations;
pub mod nitc_groups;
pub mod oauth_grants;
pub mod pagination;
pub mod passkeys;
pub mod people;
pub mod periods;
pub mod query;
pub mod quick_pick;
pub mod reports;
pub mod scope;
pub mod self_sign_in;
pub mod ses_details;
pub mod ses_reference;
pub mod sessions;
pub mod tally;
pub mod tally_passkeys;
pub mod tally_sign_in;
pub mod tally_sign_ins;
pub mod trophies;
pub mod users;

pub use self::api_tokens::ApiToken;
pub use self::categories::Category;
pub use self::environment::Environment;
pub use self::locations::Location;
pub use self::mutations::MutationRoot;
pub use self::nitc_groups::NitcGroup;
pub use self::oauth_grants::{OAuthAuthorizationRequest, OAuthGrant};
pub use self::passkeys::PasskeyInfo;
pub use self::people::Person;
pub use self::periods::{NitcExportStatus, Period};
pub use self::query::QueryRoot;
pub use self::reports::{
    CategoryMemberPeriodSummary, CategoryPeriodSummary, MemberCategoryPeriodSummary,
    MemberPeriodSummary,
};
pub use self::sessions::Session;
pub use self::users::User;

use self::dataloader::DatabaseLoader;

/// Client IP for the current request, threaded from the HTTP layer so resolvers
/// (currently just Turnstile verification) can forward it to external services.
/// `None` when the transport didn't supply one.
#[derive(Clone, Debug, Default)]
pub struct ClientIp(pub Option<String>);

impl ClientIp {
    /// Extract the client IP from an `X-Forwarded-For` header value: the first
    /// comma-separated entry, trimmed. Returns `None` for a missing/empty header.
    pub fn from_forwarded_for(value: Option<&str>) -> Self {
        Self(
            value
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        )
    }

    /// Extract the client IP from a `CloudFront-Viewer-Address` header value,
    /// which CloudFront sets (overwriting any viewer-supplied copy) to
    /// `<ip>:<port>` — IPv6 addresses are not bracketed. Returns `None` for a
    /// missing header or anything that doesn't parse as an IP address.
    pub fn from_cloudfront_viewer_address(value: Option<&str>) -> Self {
        Self(
            value
                .and_then(|v| v.trim().rsplit_once(':'))
                .map(|(ip, _port)| ip.trim_start_matches('[').trim_end_matches(']'))
                .filter(|ip| ip.parse::<std::net::IpAddr>().is_ok())
                .map(str::to_owned),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UserId(pub ID);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PersonId(pub ID);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PeriodId(pub ID);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LocationId(pub ID);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(pub ID);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CategoryId(pub ID);

/// Loads an API token's *name* only, for audit-log actor labels: the rest of a token
/// record (hash, grants) has no business in a resolver that just wants a label.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ApiTokenNameId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NitcEventId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NitcGroupId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NitcTagId(pub i32);

/// When a field's first sub-field started resolving, which is when its own resolver was done.
type FirstChildStart = OnceLock<Instant>;

tokio::task_local! {
    /// The [`FirstChildStart`] of the field whose sub-fields are being resolved.
    static PARENT_FIELD: Arc<FirstChildStart>;
}

/// Resolve a field, recording how long its own resolver took in the request's metrics.
///
/// async-graphql resolves a field's sub-fields inside the field's own future, so timing that
/// would make the root field the slowest of every request. A field's own time instead ends when
/// its first sub-field starts. It is wall time, so it includes any wait for the DataLoader.
async fn resolve_timed(
    ctx: &ExtensionContext<'_>,
    info: ResolveInfo<'_>,
    next: NextResolve<'_>,
) -> ServerResult<Option<Value>> {
    // async-graphql also calls this for each element of a list, which isn't a field.
    if matches!(info.path_node.segment, QueryPathSegment::Index(_)) {
        return next.run(ctx, info).await;
    }
    let Ok(metrics) = request_metrics::METRICS.try_with(Arc::clone) else {
        return next.run(ctx, info).await;
    };
    let (parent_type, field) = (info.parent_type, info.name);
    let has_sub_fields = !info.field.selection_set.node.items.is_empty();

    let start = Instant::now();
    let _ = PARENT_FIELD.try_with(|first_child| first_child.set(start));
    let (res, own_time) = if has_sub_fields {
        let first_child = Arc::new(FirstChildStart::new());
        let res = PARENT_FIELD
            .scope(first_child.clone(), next.run(ctx, info))
            .await;
        let end = first_child.get().copied().unwrap_or_else(Instant::now);
        (res, end - start)
    } else {
        // Most fields are scalars; they don't need anything allocated.
        let res = next.run(ctx, info).await;
        (res, start.elapsed())
    };
    metrics.record_resolver(parent_type, field, own_time);
    res
}

/// Always-on extension that counts and times resolvers and records top-level query/mutation
/// field failures. On each error it bumps
/// the per-request failure counter (consumed by the slim EMF metrics) and emits a structured
/// `graphql_error` log line for CloudWatch Logs Insights. It never alters resolver behaviour.
struct RequestMetricsExt;

impl ExtensionFactory for RequestMetricsExt {
    fn create(&self) -> Arc<dyn Extension> {
        Arc::new(RequestMetricsExtImpl)
    }
}

struct RequestMetricsExtImpl;

/// Read back the `code` extension an error already carries (set by `AuthGuard` for
/// its six failure arms), if any.
fn existing_code(err: &ServerError) -> Option<String> {
    match err.extensions.as_ref()?.get("code")? {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

#[async_graphql::async_trait::async_trait]
impl Extension for RequestMetricsExtImpl {
    async fn resolve(
        &self,
        ctx: &ExtensionContext<'_>,
        info: ResolveInfo<'_>,
        next: NextResolve<'_>,
    ) -> ServerResult<Option<Value>> {
        let parent_type = info.parent_type;
        let operation_type = match parent_type {
            "QueryRoot" => Some(OperationKind::Query),
            "MutationRoot" => Some(OperationKind::Mutation),
            _ => None,
        };
        let field = info.name;
        let mut res = resolve_timed(ctx, info, next).await;

        let Err(err) = &mut res else {
            return res;
        };

        // Classify and stamp `extensions.code`, at every depth — not just root
        // fields. The sub-field errors this exists for (e.g. Period.person on a
        // page of periods) are never at the root, so classification can't be
        // limited to the same scope as the metrics counter below. A code already
        // set by AuthGuard is left as-is; anything else defaults to INTERNAL.
        let code = existing_code(err).unwrap_or_else(|| {
            let code = error::classify(err).as_str();
            err.extensions
                .get_or_insert_with(Default::default)
                .set("code", code);
            code.to_string()
        });

        // Only observe (metrics + structured log) top-level query/mutation fields,
        // not nested object fields.
        if let Some(operation_type) = operation_type {
            let _ = request_metrics::METRICS.try_with(|m| match operation_type {
                OperationKind::Mutation => m.incr_mutation_failure(),
                _ => m.incr_query_failure(),
            });
            let (caller_type, caller_id) = crate::auth::caller_info(ctx.data_opt::<AuthInfo>());
            telemetry::GraphQlFieldError {
                operation_type,
                field,
                parent_type,
                caller_type,
                caller_id: &caller_id,
                error: &err.message,
                code: &code,
            }
            .emit();
        }
        res
    }
}

pub fn build_schema<A: App + HasDb + HasQueues + HasMail + HasRealtime + Send + Sync + 'static>(
    app: Arc<A>,
    webauthn: Arc<webauthn_rs::prelude::Webauthn>,
) -> Schema<QueryRoot<A>, MutationRoot<A>, EmptySubscription> {
    let builder = Schema::build(
        QueryRoot::new(),
        // TODO: stop passing app into MutationRoot, use .data()
        MutationRoot::new(app.clone()),
        EmptySubscription,
    )
    .data(app.clone())
    .data(webauthn)
    .extension(RequestMetricsExt)
    .extension(scope::TallySignInScope);

    // Dev-only resolver error injection. Compiled out of release builds entirely, so
    // it cannot be switched on in any deployed environment — every Lambda is a release
    // build, and `preprod`/`qa` share the production database.
    // Always installed in dev builds, so the dev bar can add targets at runtime.
    #[cfg(debug_assertions)]
    let builder =
        builder.extension(error_injection::ForceFieldErrors::from_env().unwrap_or_default());

    builder.finish()
}

pub fn get_dataloader<A: App + HasDb + HasQueues + HasMail + Send + Sync + 'static>(
    app: Arc<A>,
) -> DataLoader<DatabaseLoader<A>> {
    DataLoader::new(DatabaseLoader::new(app), request_metrics::request_spawner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A tree whose slow resolvers are known: `Root.items` (a little) and `Item.slow` (more).
    struct Root;
    struct Item;

    #[async_graphql::Object]
    impl Root {
        async fn items(&self) -> Vec<Item> {
            tokio::time::sleep(Duration::from_millis(5)).await;
            vec![Item, Item]
        }
    }

    #[async_graphql::Object]
    impl Item {
        async fn fast(&self) -> i32 {
            1
        }
        async fn slow(&self) -> i32 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            2
        }
    }

    async fn resolver_stats(query: &str) -> request_metrics::ResolverStats {
        let schema = Schema::build(Root, async_graphql::EmptyMutation, EmptySubscription)
            .extension(RequestMetricsExt)
            .finish();
        let metrics = Arc::new(request_metrics::RequestMetrics::default());
        let response = request_metrics::METRICS
            .scope(metrics.clone(), schema.execute(query))
            .await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        metrics.resolvers()
    }

    #[tokio::test]
    async fn the_slowest_resolver_is_not_merely_an_ancestor_of_it() {
        let stats = resolver_stats("{ items { fast slow } }").await;
        assert_eq!(stats.count, 5);
        assert_eq!(stats.slowest.as_deref(), Some("Item.slow"));
        assert!(stats.slowest_time >= Duration::from_millis(50));
    }

    #[tokio::test]
    async fn a_fields_own_time_stops_when_its_sub_fields_start() {
        let stats = resolver_stats("{ items { fast } }").await;
        assert_eq!(stats.count, 3);
        assert_eq!(stats.slowest.as_deref(), Some("Root.items"));
        assert!(stats.slowest_time >= Duration::from_millis(5));
    }

    fn viewer(value: Option<&str>) -> Option<String> {
        ClientIp::from_cloudfront_viewer_address(value).0
    }

    #[test]
    fn cloudfront_viewer_address_strips_port() {
        assert_eq!(
            viewer(Some("198.51.100.10:46532")).as_deref(),
            Some("198.51.100.10")
        );
        assert_eq!(
            viewer(Some("2001:db8:85a3::8a2e:370:7334:46532")).as_deref(),
            Some("2001:db8:85a3::8a2e:370:7334")
        );
        assert_eq!(
            viewer(Some("[2001:db8::1]:443")).as_deref(),
            Some("2001:db8::1")
        );
    }

    #[test]
    fn cloudfront_viewer_address_rejects_junk() {
        assert_eq!(viewer(None), None);
        assert_eq!(viewer(Some("")), None);
        assert_eq!(viewer(Some("198.51.100.10")), None);
        assert_eq!(viewer(Some("not-an-ip:443")), None);
    }
}
