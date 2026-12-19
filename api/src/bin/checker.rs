//! The `checker` CLI. See [`seslogin::checker::CheckerJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::checker::CheckerJob>().await
}
