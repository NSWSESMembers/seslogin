//! `seslogin-badge-nightly`. See [`seslogin::badge_nightly::NightlyJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::badge_nightly::NightlyJob>().await
}
