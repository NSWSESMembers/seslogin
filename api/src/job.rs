//! The shared runner for the worker Lambdas and their CLI twins.
//!
//! A worker job implements [`Job`]: its name (which is also its audit actor,
//! `system: <name>`), its command-line arguments, the arguments the deployed Lambda
//! runs with, and [`Job::run`]. The two entry points then own every convention a job
//! used to wire up by hand:
//!
//! - [`lambda_main`], for `<job>-lambda`: the Lambda runtime's tracing, the
//!   configuration from the environment, the arguments from the event
//!   ([`Job::lambda_args`]), [`Mode::Apply`] unless [`Job::lambda_mode`] says
//!   otherwise, and a failed run
//!   failing the invocation (so a scheduled run alarms and an SQS message retries).
//! - [`cli_main`], for the CLI twin: `.env` and `.env.secret`, plain `fmt` tracing,
//!   and a **dry run unless `--apply` is given**.
//!
//! Both go through [`execute`], which runs the job with `system: <name>` as its
//! [`audit::AUDIT_CONTEXT`] and a [`RequestMetrics`] accumulator, and logs the mode
//! and the DynamoDB capacity it used once it finishes, whether it succeeded or not.
//!
//! A run returns the job's own [`Job::Output`] (its stats); the Lambda answers with
//! [`Job::lambda_response`] of it. [`JobContext::runner`] says whether the Lambda or
//! the CLI is running, for the few things only the deployed job may do, such as
//! paging SNS ([`publish_sns`]): a dry run by hand reports them instead.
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
use crate::metrics::events::{self, Event, JobResult};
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

/// Which entry point is running the job.
///
/// A job's work is the same either way. Only what must never come from a run by
/// hand, such as paging the team over SNS, checks this: a CLI run reports it instead,
/// even with `--apply`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    Lambda,
    Cli,
}

/// What every job is given: its mode, its runner and the configuration both entry
/// points read from the environment.
#[derive(Clone, Debug)]
pub struct JobContext {
    pub mode: Mode,
    pub runner: Runner,
    /// `DB_PREFIX`, if set. A job that needs it asks for it through
    /// [`JobContext::db_prefix`], so one that can take it from a flag instead can.
    pub db_prefix: Option<String>,
}

impl JobContext {
    pub fn from_env(mode: Mode, runner: Runner) -> Self {
        Self {
            mode,
            runner,
            db_prefix: std::env::var("DB_PREFIX").ok(),
        }
    }

    /// `DB_PREFIX`: which tables the job reads and writes.
    pub fn db_prefix(&self) -> Result<&str> {
        self.db_prefix.as_deref().context("DB_PREFIX must be set")
    }

    /// The DynamoDB handler for this run, refusing writes in a dry run.
    pub async fn dynamodb(&self) -> Result<dynamodb::Handler> {
        Ok(dynamodb::Handler::new(self.db_prefix()?, self.mode.is_dry_run()).await)
    }
}

/// Publish an alert to the team's SNS topic. Gate it on [`Runner::Lambda`].
pub async fn publish_sns(topic_arn: &str, subject: &str, message: &str) -> Result<()> {
    let aws_cfg = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    aws_sdk_sns::Client::new(&aws_cfg)
        .publish()
        .topic_arn(topic_arn)
        .subject(subject)
        .message(message)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to publish SNS alert: {e}"))?;
    Ok(())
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

    /// What a successful run returns: `()`, or a summary for [`Job::lambda_response`].
    type Output: Send;

    /// The arguments the deployed Lambda runs with, from the invocation's event. A
    /// scheduled job ignores the event; a queue consumer reads its message from it, and
    /// a malformed event fails the invocation.
    fn lambda_args(event: &Value) -> Result<Self::Args>;

    /// The mode the deployed Lambda runs in: [`Mode::Apply`] unless the job lets its
    /// environment choose.
    fn lambda_mode() -> Mode {
        Mode::Apply
    }

    /// What the Lambda returns after a successful run.
    fn lambda_response(_output: &Self::Output) -> Value {
        json!({ "ok": true })
    }

    fn run(ctx: &JobContext, args: Self::Args)
    -> impl Future<Output = Result<Self::Output>> + Send;
}

/// Run `J` as its audit actor, logging its mode and capacity use when it finishes.
pub async fn execute<J: Job>(ctx: &JobContext, args: J::Args) -> Result<J::Output> {
    let metrics = Arc::new(RequestMetrics::default());
    // Boxed so the job's (often deep) future is not laid out inside the runtime's,
    // which can exceed rustc's query depth limit.
    let run: BoxFuture<'_, Result<J::Output>> = Box::pin(J::run(ctx, args));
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
            // Global, so a job with subcommands takes it after one too.
            .global(true)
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
    let ctx = JobContext::from_env(mode, Runner::Cli);
    execute::<J>(&ctx, args).await.map(drop)
}

/// The entry point of `J`'s Lambda. Runs [`Job::lambda_args`] of the event in
/// [`Job::lambda_mode`] ([`Mode::Apply`] by default), and fails the invocation if the
/// event can't be read or the run fails.
pub async fn lambda_main<J: Job>() -> Result<(), lambda_runtime::Error> {
    lambda_runtime::tracing::init_default_subscriber();
    lambda_runtime::run(lambda_runtime::service_fn(
        |event: lambda_runtime::LambdaEvent<Value>| async move {
            Ok::<Value, lambda_runtime::Error>(invoke::<J>(&event.payload).await?)
        },
    ))
    .await
}

/// One invocation of `J`'s Lambda, counted in the metrics whichever way it ends.
async fn invoke<J: Job>(event: &Value) -> Result<Value> {
    let started = std::time::Instant::now();
    let result = async {
        let args = J::lambda_args(event)?;
        let ctx = JobContext::from_env(J::lambda_mode(), Runner::Lambda);
        execute::<J>(&ctx, args).await
    }
    .await;
    events::emit(Event::JobRun {
        job: J::NAME.to_owned(),
        result: match result {
            Ok(_) => JobResult::Success,
            Err(_) => JobResult::Failed,
        },
        seconds: started.elapsed().as_secs_f64(),
    });
    Ok(J::lambda_response(&result?))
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
        type Output = ();

        fn lambda_args(_event: &serde_json::Value) -> Result<FakeArgs> {
            Ok(FakeArgs {
                only: None,
                fail: false,
            })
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
            runner: Runner::Cli,
            db_prefix: Some("seslogin_unit".into()),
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
        execute::<FakeJob>(
            &ctx(Mode::Apply),
            FakeJob::lambda_args(&Value::Null).unwrap(),
        )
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

    /// Reads whether to fail from its event.
    struct EventJob;

    impl Job for EventJob {
        const NAME: &'static str = "event-job";
        const ABOUT: &'static str = "";
        const APPLY_HELP: &'static str = "";
        type Args = FakeArgs;
        type Output = ();

        fn lambda_args(event: &Value) -> Result<FakeArgs> {
            let fail = event["fail"].as_bool().context("no `fail` in the event")?;
            Ok(FakeArgs { only: None, fail })
        }

        async fn run(_ctx: &JobContext, args: FakeArgs) -> Result<()> {
            anyhow::ensure!(!args.fail, "failed on purpose");
            Ok(())
        }
    }

    #[tokio::test]
    async fn an_invocation_is_counted_however_it_ends() {
        for (event, expected) in [
            (json!({"fail": false}), JobResult::Success),
            (json!({"fail": true}), JobResult::Failed),
            (json!({}), JobResult::Failed),
        ] {
            let (result, events) = events::capture(invoke::<EventJob>(&event)).await;
            assert_eq!(result.is_ok(), expected == JobResult::Success);
            let [Event::JobRun { job, result, .. }] = events.as_slice() else {
                panic!("{events:?}");
            };
            assert_eq!((job.as_str(), *result), ("event-job", expected));
        }
    }
}
