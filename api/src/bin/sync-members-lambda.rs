//! `seslogin-sync-members`. See [`seslogin::member_sync_job::MemberSyncJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::member_sync_job::MemberSyncJob>().await
}
