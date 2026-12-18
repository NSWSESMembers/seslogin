//! `seslogin-dispatcher`. See [`seslogin::dispatcher::DispatcherJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::dispatcher::DispatcherJob>().await
}
