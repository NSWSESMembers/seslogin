//! The `activity-summary` CLI. See [`seslogin::activity_summary::SummaryJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::activity_summary::SummaryJob>().await
}
