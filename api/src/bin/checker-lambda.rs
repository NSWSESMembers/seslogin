//! `seslogin-checker`. See [`seslogin::checker::CheckerJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::checker::CheckerJob>().await
}
