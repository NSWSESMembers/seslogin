//! Run the nightly badge evaluation by hand. See [`seslogin::badge_nightly::NightlyJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::badge_nightly::NightlyJob>().await
}
