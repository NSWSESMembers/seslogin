//! Print what `/metrics` would serve, from the database `DB_PREFIX` names. Reads only.
//! See [`seslogin::metrics`].

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    seslogin::load_cli_env();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let prefix = std::env::var("DB_PREFIX")?;
    let db = seslogin::dynamodb::Handler::new(&prefix, true).await;
    print!("{}", seslogin::metrics::scrape(&db).await);
    Ok(())
}
