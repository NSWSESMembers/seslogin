//! The `sync-directory` CLI. See [`seslogin::directory_sync::DirectoryJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::directory_sync::DirectoryJob>().await
}
