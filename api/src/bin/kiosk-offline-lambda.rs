//! `seslogin-kiosk-offline`. See [`seslogin::kiosk_offline::OfflineJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::kiosk_offline::OfflineJob>().await
}
