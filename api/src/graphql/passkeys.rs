//! Passkeys saved on an admin user's account.

use anyhow::{Result, anyhow};
use async_graphql::{Context, Object, SimpleObject};
use std::sync::Arc;
use tracing::info;

use super::auth::{AuthGuard, AuthRequirement, require_not_oauth_grant};
use super::error::ApiError;
use crate::app::{App, HasDb};
use crate::auth::{self, AuthInfo};
use crate::db::{self, PasskeyStore, UserStore};
use crate::metrics::events::{self, Event, LoginMethod, LoginResult, LoginSite};

/// Metadata for a stored passkey credential (never returns the private key material).
#[derive(SimpleObject, Clone, Debug)]
pub struct PasskeyInfo {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// The `webauthn_state` kind of an admin-site passkey registration challenge.
const ADMIN_REGISTRATION_STATE_KIND: &str = "reg";

/// `finishPasskeyLogin`'s answer to a member's passkey, which signs in to Tally only.
/// A `FORBIDDEN` error, so the admin login page shows it as written.
pub(crate) const TALLY_PASSKEY_ON_ADMIN_LOGIN: &str =
    "That passkey is for signing in to Tally, not SESLogin. Sign in with your email instead.";

#[derive(async_graphql::SimpleObject)]
pub(super) struct PasskeyChallenge {
    pub(super) challenge_id: String,
    pub(super) options_json: String,
}

/// `MutationRoot`'s fields for this module.
pub struct PasskeysMutation<A> {
    pub(super) app: Arc<A>,
}

#[Object]
impl<A: App + HasDb + Send + Sync + 'static> PasskeysMutation<A> {
    // ── Passkey (WebAuthn) mutations ─────────────────────────────────────────

    /// Start passkey registration for the authenticated user.
    /// Returns a JSON challenge to pass to the browser's WebAuthn API.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn begin_passkey_registration(&self, ctx: &Context<'_>) -> Result<PasskeyChallenge> {
        require_not_oauth_grant(ctx, "Adding a passkey")?;
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Not authenticated")),
        };

        // What the OS/password manager shows: the email. The user handle stays
        // tied to the user ID (see `passkey::user_handle`).
        let display_name = self
            .app
            .db()
            .get_users(&[&user_id])
            .await?
            .into_iter()
            .next()
            .flatten()
            .map(|u| u.email)
            .unwrap_or_else(|| user_id.clone());

        let webauthn = ctx.data_unchecked::<Arc<webauthn_rs::prelude::Webauthn>>();
        let challenge = crate::passkey::start_registration(
            self.app.db(),
            webauthn,
            &db::PasskeyOwner::User(user_id.clone()),
            &display_name,
            ADMIN_REGISTRATION_STATE_KIND,
            &user_id,
        )
        .await?;
        Ok(PasskeyChallenge {
            challenge_id: challenge.challenge_id,
            options_json: challenge.options_json,
        })
    }

    /// Finish passkey registration: verify the browser response and store the credential.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn finish_passkey_registration(
        &self,
        ctx: &Context<'_>,
        challenge_id: String,
        credential_json: String,
        name: String,
    ) -> Result<PasskeyInfo> {
        require_not_oauth_grant(ctx, "Adding a passkey")?;
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Not authenticated")),
        };

        let webauthn = ctx.data_unchecked::<Arc<webauthn_rs::prelude::Webauthn>>();
        let cred = crate::passkey::finish_registration(
            self.app.db(),
            webauthn,
            &challenge_id,
            ADMIN_REGISTRATION_STATE_KIND,
            &user_id,
            &credential_json,
            &db::PasskeyOwner::User(user_id.clone()),
            &name,
        )
        .await?;
        Ok(PasskeyInfo {
            id: cred.id,
            name: cred.name,
            created_at: cred.created_at as i64,
            last_used_at: None,
        })
    }

    /// Start a discoverable passkey login (no username required).
    /// Returns a JSON challenge to pass to the browser's WebAuthn API.
    async fn begin_passkey_login(&self, ctx: &Context<'_>) -> Result<PasskeyChallenge> {
        use webauthn_rs::prelude::*;

        let webauthn = ctx.data_unchecked::<Arc<Webauthn>>();
        let (rcr, auth_state) = webauthn
            .start_discoverable_authentication()
            .map_err(|e| anyhow!("Failed to start passkey login: {}", e))?;

        let options_json = serde_json::to_string(&rcr.public_key)
            .map_err(|e| anyhow!("Failed to serialize login options: {}", e))?;
        let state_json = serde_json::to_string(&auth_state)
            .map_err(|e| anyhow!("Failed to serialize auth state: {}", e))?;

        let challenge_id = nanoid::nanoid!(32);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires_at = now + 5 * 60;

        self.app
            .db()
            .put_webauthn_state(
                &challenge_id,
                crate::passkey::LOGIN_STATE_KIND,
                None,
                &state_json,
                expires_at,
            )
            .await?;

        Ok(PasskeyChallenge {
            challenge_id,
            options_json,
        })
    }

    /// Finish passkey login: verify the browser response and return an opaque session token.
    async fn finish_passkey_login(
        &self,
        ctx: &Context<'_>,
        challenge_id: String,
        credential_json: String,
    ) -> Result<Option<String>> {
        let note = |result| {
            events::emit(Event::Login {
                site: LoginSite::Admin,
                method: LoginMethod::Passkey,
                result,
            })
        };
        let webauthn = ctx.data_unchecked::<Arc<webauthn_rs::prelude::Webauthn>>();
        let Some(stored) =
            crate::passkey::verify_login(self.app.db(), webauthn, &challenge_id, &credential_json)
                .await
                .inspect_err(|_| note(LoginResult::Error))?
        else {
            note(LoginResult::PasskeyRefused);
            return Ok(None);
        };
        let cred_id_str = stored.id;

        // A member's passkey is for Tally only. It shares this site's relying party,
        // so the browser offers it here too: say what it is rather than "failed".
        // Checked after verifying, so the answer says nothing about a credential the
        // caller can't sign with.
        let user_id = match &stored.owner {
            db::PasskeyOwner::User(id) => id.clone(),
            db::PasskeyOwner::Member(_) => {
                info!("finish_passkey_login: member passkey {}", cred_id_str);
                note(LoginResult::NoAccount);
                return Err(ApiError::forbidden(TALLY_PASSKEY_ON_ADMIN_LOGIN).into());
            }
        };

        match self
            .app
            .db()
            .get_users(&[&user_id])
            .await
            .inspect_err(|_| note(LoginResult::Error))?
            .into_iter()
            .next()
            .flatten()
        {
            Some(user) if user.enabled => {}
            _ => {
                info!(
                    "finish_passkey_login: user disabled or missing id={}",
                    user_id
                );
                note(LoginResult::NoAccount);
                return Ok(None);
            }
        }

        let token = auth::issue_user_token(&*self.app, &user_id)
            .await
            .inspect_err(|_| note(LoginResult::Error))?;
        note(LoginResult::Success);
        info!(
            "Passkey login for user_id={} cred_id={}",
            user_id, cred_id_str
        );
        Ok(Some(token))
    }

    /// Rename one of the authenticated user's passkeys.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn rename_passkey(
        &self,
        ctx: &Context<'_>,
        id: String,
        name: String,
    ) -> Result<PasskeyInfo> {
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Not authenticated")),
        };

        let cred = self
            .app
            .db()
            .get_webauthn_credential(&id)
            .await?
            .ok_or_else(|| anyhow!("Passkey not found"))?;

        if cred.owner != db::PasskeyOwner::User(user_id) {
            return Err(anyhow!("Passkey not found"));
        }

        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return Err(anyhow!("Name cannot be empty"));
        }

        self.app
            .db()
            .update_webauthn_credential(&id, db::WebauthnCredentialUpdate::Rename(trimmed.clone()))
            .await?;

        Ok(PasskeyInfo {
            id: cred.id,
            name: trimmed,
            created_at: cred.created_at as i64,
            last_used_at: cred.last_used_at.map(|t| t as i64),
        })
    }

    /// Delete one of the authenticated user's passkeys.
    #[graphql(guard = "AuthGuard::new(AuthRequirement::User)")]
    async fn delete_passkey(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
        let user_id = match ctx.data_opt::<AuthInfo>() {
            Some(AuthInfo::User { id, .. }) => id.clone(),
            _ => return Err(anyhow!("Not authenticated")),
        };

        let cred = self
            .app
            .db()
            .get_webauthn_credential(&id)
            .await?
            .ok_or_else(|| anyhow!("Passkey not found"))?;

        if cred.owner != db::PasskeyOwner::User(user_id) {
            return Err(anyhow!("Passkey not found"));
        }

        self.app.db().delete_webauthn_credential(&id).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    // Sanitized fixture captured from a real 0.4.x Passkey serialization. Key bytes are zeroed.
    // This test exists to catch webauthn-rs serde format changes during library upgrades — if
    // deserialization breaks here after a version bump, stored passkeys in DynamoDB are at risk.
    const PASSKEY_JSON_V0_4: &str = r#"{"cred":{"cred_id":"AAAAAAAAAAAAAAAAAAAAAAAAAAAA","cred":{"type_":"ES256","key":{"EC_EC2":{"curve":"SECP256R1","x":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","y":"BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}},"counter":0,"transports":null,"user_verified":true,"backup_eligible":true,"backup_state":true,"registration_policy":"preferred","extensions":{"cred_protect":"NotRequested","hmac_create_secret":"NotRequested","appid":"NotRequested","cred_props":"Ignored"},"attestation":{"data":"None","metadata":"None"},"attestation_format":"None"}}"#;

    #[test]
    fn passkey_json_round_trips() {
        use webauthn_rs::prelude::Passkey;
        let passkey: Passkey = serde_json::from_str(PASSKEY_JSON_V0_4).expect(
            "stored passkey JSON must deserialize — format changed after webauthn-rs upgrade?",
        );
        let reserialized =
            serde_json::to_string(&passkey).expect("passkey must reserialize to JSON");
        // What 0.5 wrote for it. If this changes, a rollback of the API may not be able to
        // read the passkeys used in the meantime.
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        let written_by_v0_5 = PASSKEY_JSON_V0_4.replace(
            r#""attestation_format":"None""#,
            r#""attestation_format":"none""#,
        );
        assert_eq!(json(&reserialized), json(&written_by_v0_5));
        let reparsed: Passkey =
            serde_json::from_str(&reserialized).expect("reserialized passkey must round-trip");
        let rereserialized =
            serde_json::to_string(&reparsed).expect("reparsed passkey must reserialize");
        assert_eq!(
            reserialized, rereserialized,
            "passkey JSON must be stable across serde round trips"
        );
    }
}
