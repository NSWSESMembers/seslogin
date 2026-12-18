//! The `badge-congrats` CLI. See [`seslogin::badge_congrats::CongratsJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::badge_congrats::CongratsJob>().await
}
