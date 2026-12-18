//! `seslogin-badge-congrats`. See [`seslogin::badge_congrats::CongratsJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::badge_congrats::CongratsJob>().await
}
