//! Passkeys saved on an admin user's account.

use async_graphql::SimpleObject;

/// Metadata for a stored passkey credential (never returns the private key material).
#[derive(SimpleObject, Clone, Debug)]
pub struct PasskeyInfo {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}
