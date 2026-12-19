//! The `nitc-export` CLI. See [`seslogin::nitc_export_job::NitcExportJob`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::job::cli_main::<seslogin::nitc_export_job::NitcExportJob>().await
}
