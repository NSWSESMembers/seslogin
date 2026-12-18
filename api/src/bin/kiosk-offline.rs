//! The `kiosk-offline` CLI. See [`seslogin::kiosk_offline::OfflineJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::kiosk_offline::OfflineJob>().await
}
