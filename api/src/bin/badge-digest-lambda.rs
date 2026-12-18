//! `seslogin-badge-digest`. See [`seslogin::badge_digest::DigestJob`].

#[tokio::main]
async fn main() -> Result<(), lambda_runtime::Error> {
    seslogin::job::lambda_main::<seslogin::badge_digest::DigestJob>().await
}
