//! The `sync-members` CLI. See [`seslogin::member_sync_job::MemberSyncJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::member_sync_job::MemberSyncJob>().await
}
