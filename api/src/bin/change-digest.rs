//! The `change-digest` CLI. See [`seslogin::change_digest_job::ChangeDigestJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::change_digest_job::ChangeDigestJob>().await
}
