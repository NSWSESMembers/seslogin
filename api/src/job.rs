//! The shared runner for the worker Lambdas and their CLI twins.
//!
//! A worker job implements [`Job`]: its name (which is also its audit actor,
//! `system: <name>`), its command-line arguments, the arguments the deployed Lambda
//! runs with, and [`Job::run`]. The two entry points then own every convention a job
//! used to wire up by hand:
//!
//! - [`lambda_main`], for `<job>-lambda`: the Lambda runtime's tracing, the
//!   configuration from the environment, always [`Mode::Apply`], and a failed run
//!   failing the invocation (so a scheduled run alarms and an SQS message retries).
//! - [`cli_main`], for the CLI twin: `.env` and `.env.secret`, plain `fmt` tracing,
//!   and a **dry run unless `--apply` is given**.
//!
//! Both go through [`execute`], which runs the job with `system: <name>` as its
//! [`audit::AUDIT_CONTEXT`] and a [`RequestMetrics`] accumulator, and logs the mode
//! and the DynamoDB capacity it used once it finishes, whether it succeeded or not.
//!
//! A job binary is then only the entry point naming its job:
//!
//! ```ignore
//! #[tokio::main]
//! async fn main() -> Result<(), lambda_runtime::Error> {
//!     seslogin::job::lambda_main::<seslogin::badge_nightly::NightlyJob>().await
//! }
//! ```

use std::ffi::OsString;
use std::future::Future;
use std::sync::Arc;

use anyhow::{Context, Result};
use async_graphql::futures_util::future::BoxFuture;
use clap::{Arg, ArgAction, ArgMatches, Args, Command, FromArgMatches};
use serde_json::{Value, json};

use crate::audit::{self, AuditContext};
use crate::dynamodb;
use crate::request_metrics::{self, RequestMetrics};

/// Whether a run may write (and send) or only reports what it would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    DryRun,
    Apply,
}

impl Mode {
    pub fn is_dry_run(self) -> bool {
        self == Self::DryRun
    }

    /// As logged: `dry-run` or `apply`.
    pub fn label(self) -> &'static str {
        match self {
            Self::DryRun => "dry-run",
            Self::Apply => "apply",
        }
    }
}

/// What every job is given: its mode and the configuration both entry points read
/// from the environment.
#[derive(Clone, Debug)]
pub struct JobContext {
    pub mode: Mode,
    /// `DB_PREFIX`: which tables the job reads and writes.
    pub db_prefix: String,
}

impl JobContext {
    pub fn from_env(mode: Mode) -> Result<Self> {
        let db_prefix = std::env::var("DB_PREFIX").context("DB_PREFIX must be set")?;
        Ok(Self { mode, db_prefix })
    }

    /// The DynamoDB handler for this run, refusing writes in a dry run.
    pub async fn dynamodb(&self) -> dynamodb::Handler {
        dynamodb::Handler::new(&self.db_prefix, self.mode.is_dry_run()).await
    }
}

/// A worker job, run by [`lambda_main`] and [`cli_main`]. See the module docs.
pub trait Job {
    /// The job's name, recorded as the audit actor `system: <NAME>`.
    const NAME: &'static str;
    /// The CLI's description, shown by `--help`.
    const ABOUT: &'static str;
    /// The help text of the CLI's `--apply` flag: what it does, and what a dry run
    /// does instead.
    const APPLY_HELP: &'static str;

    /// The CLI's arguments, beyond `--apply`.
    type Args: Args + Send;

    /// The arguments the deployed Lambda runs with.
    fn lambda_args() -> Self::Args;

    fn run(ctx: &JobContext, args: Self::Args) -> impl Future<Output = Result<()>> + Send;
}

/// Run `J` as its audit actor, logging its mode and capacity use when it finishes.
pub async fn execute<J: Job>(ctx: &JobContext, args: J::Args) -> Result<()> {
    let metrics = Arc::new(RequestMetrics::default());
    // Boxed so the job's (often deep) future is not laid out inside the runtime's,
    // which can exceed rustc's query depth limit.
    let run: BoxFuture<'_, Result<()>> = Box::pin(J::run(ctx, args));
    let result = request_metrics::METRICS
        .scope(
            metrics.clone(),
            audit::scope(AuditContext::system(J::NAME), run),
        )
        .await;
    tracing::info!(
        "mode={} rru={:.1} wru={:.1}",
        ctx.mode.label(),
        metrics.read_units(),
        metrics.write_units(),
    );
    result
}

/// The CLI twin's command line: `--apply` and the job's own arguments.
pub fn cli_command<J: Job>() -> Command {
    let command = Command::new(J::NAME).about(J::ABOUT).arg(
        Arg::new("apply")
            .long("apply")
            .action(ArgAction::SetTrue)
            .help(J::APPLY_HELP),
    );
    J::Args::augment_args(command)
}

fn from_matches<J: Job>(matches: &ArgMatches) -> Result<(Mode, J::Args), clap::Error> {
    let mode = if matches.get_flag("apply") {
        Mode::Apply
    } else {
        Mode::DryRun
    };
    Ok((mode, J::Args::from_arg_matches(matches)?))
}

/// Parse a command line (the binary's name first) for `J`'s CLI twin.
pub fn parse_cli<J: Job, I, T>(argv: I) -> Result<(Mode, J::Args), clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    from_matches::<J>(&cli_command::<J>().try_get_matches_from(argv)?)
}

/// The entry point of `J`'s CLI twin. A dry run unless `--apply` is given.
pub async fn cli_main<J: Job>() -> Result<()> {
    let matches = cli_command::<J>().get_matches();
    let (mode, args) = from_matches::<J>(&matches).unwrap_or_else(|e| e.exit());
    crate::load_cli_env();
    tracing_subscriber::fmt::init();
    let ctx = JobContext::from_env(mode)?;
    execute::<J>(&ctx, args).await
}

/// The entry point of `J`'s Lambda. Ignores the event, runs [`Job::lambda_args`] in
/// [`Mode::Apply`], and fails the invocation if the run fails.
pub async fn lambda_main<J: Job>() -> Result<(), lambda_runtime::Error> {
    lambda_runtime::tracing::init_default_subscriber();
    lambda_runtime::run(lambda_runtime::service_fn(
        |_event: lambda_runtime::LambdaEvent<Value>| async {
            let ctx = JobContext::from_env(Mode::Apply)?;
            execute::<J>(&ctx, J::lambda_args()).await?;
            Ok::<Value, lambda_runtime::Error>(json!({ "ok": true }))
        },
    ))
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{AUDIT_CONTEXT, Actor};
    use std::sync::Mutex;

    /// What each run saw: its mode, its audit actor, whether metrics were in scope,
    /// and whether it was given `--only`.
    type Seen = (Mode, Option<Actor>, bool, bool);
    static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());

    #[derive(clap::Args)]
    struct FakeArgs {
        #[arg(long)]
        only: Option<String>,
        #[arg(long)]
        fail: bool,
    }

    struct FakeJob;

    impl Job for FakeJob {
        const NAME: &'static str = "fake-job";
        const ABOUT: &'static str = "A job for the tests.";
        const APPLY_HELP: &'static str = "Do it for real.";
        type Args = FakeArgs;

        fn lambda_args() -> FakeArgs {
            FakeArgs {
                only: None,
                fail: false,
            }
        }

        async fn run(ctx: &JobContext, args: FakeArgs) -> Result<()> {
            let actor = AUDIT_CONTEXT.try_with(|c| c.actor.clone()).ok();
            let metrics = request_metrics::METRICS.try_with(|_| ()).is_ok();
            SEEN.lock()
                .unwrap()
                .push((ctx.mode, actor, metrics, args.only.is_some()));
            if args.fail {
                anyhow::bail!("failed on purpose");
            }
            Ok(())
        }
    }

    fn ctx(mode: Mode) -> JobContext {
        JobContext {
            mode,
            db_prefix: "seslogin_unit".into(),
        }
    }

    #[test]
    fn cli_is_a_dry_run_unless_told_to_apply() {
        let (mode, args) = parse_cli::<FakeJob, _, _>(["fake-job"]).unwrap();
        assert_eq!(mode, Mode::DryRun);
        assert!(args.only.is_none());

        let (mode, args) =
            parse_cli::<FakeJob, _, _>(["fake-job", "--apply", "--only", "x"]).unwrap();
        assert_eq!(mode, Mode::Apply);
        assert_eq!(args.only.as_deref(), Some("x"));

        assert!(parse_cli::<FakeJob, _, _>(["fake-job", "--nope"]).is_err());
    }

    #[test]
    fn cli_help_carries_the_jobs_text() {
        let help = cli_command::<FakeJob>().render_long_help().to_string();
        assert!(help.contains("A job for the tests."), "{help}");
        assert!(help.contains("Do it for real."), "{help}");
        assert!(help.contains("--only"), "{help}");
    }

    #[tokio::test]
    async fn execute_runs_as_the_jobs_system_actor_and_passes_errors_on() {
        SEEN.lock().unwrap().clear();
        execute::<FakeJob>(&ctx(Mode::Apply), FakeJob::lambda_args())
            .await
            .unwrap();
        let err = execute::<FakeJob>(
            &ctx(Mode::DryRun),
            FakeArgs {
                only: Some("x".into()),
                fail: true,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "failed on purpose");

        let actor = Some(Actor::system("fake-job"));
        assert_eq!(
            *SEEN.lock().unwrap(),
            vec![
                (Mode::Apply, actor.clone(), true, false),
                (Mode::DryRun, actor, true, true),
            ]
        );
    }
}
