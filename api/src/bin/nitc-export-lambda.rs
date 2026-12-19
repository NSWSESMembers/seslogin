//! `seslogin-nitc-export`. See [`seslogin::nitc_export_job::NitcExportJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::nitc_export_job::NitcExportJob>().await
}
