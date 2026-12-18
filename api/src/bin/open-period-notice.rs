//! The `open-period-notice` CLI. See [`seslogin::open_period_notice::NoticeJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::open_period_notice::NoticeJob>().await
}
