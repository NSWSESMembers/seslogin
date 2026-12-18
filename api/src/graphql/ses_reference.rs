//! Reference data read live from the SES API.

use super::auth::{AuthGuard, AuthRequirement};
use crate::app::App;
use crate::app::HasDb;
use crate::db::NitcGroupStore;
use crate::ses_api;
use anyhow::Result;
use anyhow::anyhow;
use async_graphql::Context;
use async_graphql::ID;
use async_graphql::Object;
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::warn;
use xxhash_rust::xxh64::xxh64;

#[derive(Clone, Debug)]
struct SesHeadquarters {
    rec: ses_api::SesHeadquarters,
}

impl SesHeadquarters {
    fn new(rec: ses_api::SesHeadquarters) -> Self {
        Self { rec }
    }

    fn opaque_id_for_ses_id(ses_id: i64) -> ID {
        let input = format!("SES Headquarters {}", ses_id);
        let hash = xxh64(input.as_bytes(), 0);
        ID(format!("{:016x}", hash))
    }
}

#[Object]
impl SesHeadquarters {
    async fn id(&self) -> ID {
        let ses_id = self.rec.id.expect("sesId should always be present");
        Self::opaque_id_for_ses_id(ses_id)
    }

    async fn ses_id(&self) -> ID {
        ID(self
            .rec
            .id
            .expect("sesId should always be present")
            .to_string())
    }

    async fn name(&self) -> &Option<String> {
        &self.rec.name
    }

    async fn code(&self) -> &Option<String> {
        &self.rec.code
    }

    async fn latitude(&self) -> Option<f64> {
        self.rec.latitude
    }

    async fn longitude(&self) -> Option<f64> {
        self.rec.longitude
    }

    #[graphql(name = "type")]
    async fn type_(&self) -> &Option<String> {
        &self.rec.headquarters_type
    }

    async fn status(&self) -> &Option<String> {
        &self.rec.status
    }

    async fn zone(&self) -> Option<SesHeadquarters> {
        self.rec
            .zone
            .as_deref()
            .cloned()
            .and_then(|zone| zone.id.map(|_| SesHeadquarters::new(zone)))
    }
}

#[derive(Clone, Debug)]
pub(super) struct SesNonIncidentTag {
    pub(super) id: i32,
    pub(super) name: String,
    pub(super) primary_activity_name: String,
}

#[Object]
impl SesNonIncidentTag {
    async fn id(&self) -> String {
        self.id.to_string()
    }

    async fn name(&self) -> &str {
        &self.name
    }

    async fn primary_activity_name(&self) -> &str {
        &self.primary_activity_name
    }
}

fn make_ses_client() -> Result<ses_api::SesClient> {
    let base_url =
        std::env::var("SES_API_BASE_URL").map_err(|_| anyhow!("SES_API_BASE_URL is required"))?;
    let api_key = std::env::var("SES_API_KEY").map_err(|_| anyhow!("SES_API_KEY is required"))?;
    let page_limit = std::env::var("SES_PAGE_LIMIT")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(500);
    let max_retries = std::env::var("SES_SYNC_MAX_RETRIES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3);
    ses_api::SesClient::new(base_url, api_key, page_limit, max_retries)
}

/// `QueryRoot`'s fields for this module.
pub struct SesReferenceQuery<A>(pub(super) PhantomData<A>);

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> SesReferenceQuery<A> {
    #[graphql(
        name = "ses_headquarters",
        guard = "AuthGuard::new(AuthRequirement::SuperUser)"
    )]
    async fn ses_headquarters(&self) -> Result<Vec<SesHeadquarters>> {
        let ses_client = make_ses_client()?;
        let headquarters = ses_client.list_headquarters_cached().await?;
        Ok(headquarters
            .iter()
            .filter_map(|hq| {
                if hq.id.is_none() {
                    warn!("Skipping SES headquarters with null id: {}", hq);
                    return None;
                }
                Some(SesHeadquarters::new(hq.clone()))
            })
            .collect())
    }

    #[graphql(
        name = "ses_nonincident_types",
        guard = "AuthGuard::new(AuthRequirement::SuperUser)"
    )]
    async fn ses_nonincident_types(&self) -> Result<Vec<String>> {
        let ses_client = make_ses_client()?;
        let types = ses_client.fetch_nonincident_types_cached().await?;
        Ok((*types).clone())
    }

    #[graphql(
        name = "ses_nonincident_tags",
        guard = "AuthGuard::new(AuthRequirement::SuperUser)"
    )]
    async fn ses_nonincident_tags(&self, ctx: &Context<'_>) -> Result<Vec<SesNonIncidentTag>> {
        let app = ctx.data_unchecked::<Arc<A>>();
        let tags = app.db().list_nitc_tags().await?;
        let mut result: Vec<SesNonIncidentTag> = tags
            .into_iter()
            .map(|t| SesNonIncidentTag {
                id: t.id,
                name: t.name,
                primary_activity_name: t.primary_activity_name,
            })
            .collect();
        result.sort_by_key(|t| t.id);
        Ok(result)
    }

    #[graphql(
        name = "ses_participant_types",
        guard = "AuthGuard::new(AuthRequirement::SuperUser)"
    )]
    async fn ses_participant_types(&self) -> Result<Vec<String>> {
        let ses_client = make_ses_client()?;
        let types = ses_client.fetch_participant_types_cached().await?;
        Ok((*types).clone())
    }
}
