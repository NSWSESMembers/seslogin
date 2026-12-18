//! `seslogin-activity-summary`. See [`seslogin::activity_summary::SummaryJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::activity_summary::SummaryJob>().await
}
