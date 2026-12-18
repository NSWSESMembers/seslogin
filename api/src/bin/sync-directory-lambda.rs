//! `seslogin-sync-directory`. See [`seslogin::directory_sync::DirectoryJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::directory_sync::DirectoryJob>().await
}
