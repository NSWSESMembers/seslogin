//! The `badge-digest` CLI. See [`seslogin::badge_digest::DigestJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::badge_digest::DigestJob>().await
}
