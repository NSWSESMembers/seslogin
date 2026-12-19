//! `seslogin-sync-locations`. See [`seslogin::location_sync::LocationJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::location_sync::LocationJob>().await
}
