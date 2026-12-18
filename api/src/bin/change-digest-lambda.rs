//! `seslogin-change-digest`. See [`seslogin::change_digest_job::ChangeDigestJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::change_digest_job::ChangeDigestJob>().await
}
