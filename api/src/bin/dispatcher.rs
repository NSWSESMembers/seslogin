//! The `dispatcher` CLI. See [`seslogin::dispatcher::DispatcherJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::dispatcher::DispatcherJob>().await
}
