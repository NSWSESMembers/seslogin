//! `seslogin-open-period-notice`. See [`seslogin::open_period_notice::NoticeJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::open_period_notice::NoticeJob>().await
}
