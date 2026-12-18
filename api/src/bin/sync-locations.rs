//! The `sync-locations` CLI. See [`seslogin::location_sync::LocationJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::location_sync::LocationJob>().await
}
