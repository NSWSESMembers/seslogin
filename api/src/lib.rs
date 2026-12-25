pub mod ably;
pub mod activity_summary;
pub mod app;
pub mod audit;
pub mod auth;
pub mod badge_congrats;
pub mod badge_digest;
pub mod badge_nightly;
pub mod badge_store;
pub mod badges;
pub mod base_url;
pub mod change_digest;
pub mod change_digest_job;
pub mod checker;
pub mod client_info;
pub mod clock;
pub mod cloudwatch_logs;
pub mod db;
pub mod db_check;
pub mod directory_sync;
pub mod dispatcher;
pub mod dynamodb;
pub mod environment;
pub mod expire;
pub mod graphql;
pub mod healthcheck;
pub mod honeycomb;
pub mod job;
pub mod kiosk_key_reconcile;
pub mod kiosk_offline;
pub mod local_dev;
pub mod location_sync;
pub mod mail;
pub mod mcp;
pub mod member_settings;
pub mod member_sync;
pub mod member_sync_job;
pub mod metrics;
pub mod mockdb;
pub mod mockmail;
pub mod mockqueue;
pub mod mockrealtime;
pub mod nitc_export;
pub mod nitc_export_job;
pub mod nonce;
pub mod oauth;
pub mod oauth_clients;
pub mod oauth_http;
pub mod offline_alert;
pub mod open_period_notice;
pub mod passkey;
pub mod period_auto_close;
pub mod period_email;
pub mod period_link;
pub mod queue;
pub mod realtime;
pub mod request_metrics;
pub mod server;
pub mod server_secret;
pub mod ses_api;
pub mod sesmail;
pub mod session_key;
pub mod session_retire;
pub mod sqs;
pub mod tally_assertion;
pub mod tally_sign_in;
pub mod telemetry;
pub mod text_table;
pub mod toolbox;
pub mod trophies;
pub mod trophy_nightly;
pub mod trophy_scan;
pub mod turnstile;

/// Load local `.env`/`.env.secret` for CLI / dev binaries. The Lambda binaries
/// don't call this. AWS profile defaulting is handled natively by
/// [`aws_config_loader`], not by mutating the environment.
pub fn load_cli_env() {
    dotenvy::from_filename(".env").ok();
    dotenvy::from_filename(".env.secret").ok();
}

/// AWS SDK config loader with the project's default profile applied. Defaults to
/// the new account's `seslogin` SSO profile for local/CLI use, but only when
/// `AWS_PROFILE` is unset *and* no credentials are already present in the
/// environment — so an explicit `AWS_PROFILE`, the Lambda execution role, and
/// CI's OIDC credentials (all of which set `AWS_ACCESS_KEY_ID`) take precedence.
/// Callers `.load().await`, optionally adding region/credential overrides first.
pub fn aws_config_loader() -> aws_config::ConfigLoader {
    let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());
    if std::env::var_os("AWS_PROFILE").is_none() && std::env::var_os("AWS_ACCESS_KEY_ID").is_none()
    {
        loader = loader.profile_name("seslogin");
    }
    loader
}
