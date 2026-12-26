//! Things that happen in SESLogin that Prometheus counts, beyond what a request's own log
//! line says. Each is logged as one flat JSON line with `log_type` "metric", which
//! [`super::ingest`] counts.
//!
//! Emitting one costs a line of output and can't fail, so no caller waits on it or
//! handles an error. Nothing may be in one that isn't fit for a log: no names, emails or
//! secrets.

use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};

use crate::mail::EmailKind;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    SignIn(Attendance),
    /// An open sign-in was closed, however that was done.
    SignOut(Attendance),
    /// An attempt to log in to one of our sites, as an admin or a member. Kiosks don't:
    /// their failures are requests with `auth_rejected`.
    Login {
        site: LoginSite,
        method: LoginMethod,
        result: LoginResult,
    },
    /// An email was handed to Amazon SES, or couldn't be. What happened to it next is in
    /// [`super::ses_events`].
    Email {
        kind: EmailKind,
        result: SendResult,
    },
    /// A worker job's Lambda finished ([`crate::job`]). One that timed out, or was killed,
    /// logs nothing.
    JobRun {
        job: String,
        result: JobResult,
        seconds: f64,
    },
    /// A queued NITC export was worked on. A failed one is retried, so can be several.
    NitcExport {
        stage: NitcStage,
        outcome: NitcOutcome,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobResult {
    Success,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NitcStage {
    /// Assigning a period to its NITC event.
    Period,
    /// Sending an event to SES.
    Event,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NitcOutcome {
    /// The period is on its event, which is to be sent.
    Assigned,
    /// The period no longer qualifies, and was taken off its event.
    Detached,
    /// The event was sent to SES.
    Synced,
    AlreadySynced,
    /// A newer change to the event is queued behind this one.
    Stale,
    NoLivePeriods,
    /// It doesn't qualify for export, as most periods don't.
    Skipped,
    Failed,
}

impl NitcStage {
    /// The outcomes this stage can have.
    pub(super) fn outcomes(self) -> &'static [NitcOutcome] {
        use NitcOutcome::*;
        match self {
            Self::Period => &[Assigned, Detached, AlreadySynced, Skipped, Failed],
            Self::Event => &[Synced, AlreadySynced, Stale, NoLivePeriods, Skipped, Failed],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendResult {
    /// SES took it to send.
    Accepted,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginSite {
    Admin,
    Tally,
    MemberSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginMethod {
    /// An emailed code.
    Code,
    Passkey,
}

/// How an attempt went. The sites deliberately tell the person less than this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginResult {
    Success,
    /// No code is outstanding for the email: never sent, already used, or expired long
    /// enough ago to be gone.
    NoCode,
    CodeExpired,
    TooManyAttempts,
    WrongCode,
    /// The passkey is unknown, doesn't verify, or its challenge expired.
    PasskeyRefused,
    /// The code or passkey was right, but nobody may log in with it here: no such
    /// account, or a disabled one.
    NoAccount,
    /// Our fault, such as a database error.
    Error,
}

impl LoginMethod {
    /// The results an attempt with this method can have.
    pub(super) fn results(self) -> &'static [LoginResult] {
        use LoginResult::*;
        match self {
            Self::Code => &[
                Success,
                NoCode,
                CodeExpired,
                TooManyAttempts,
                WrongCode,
                NoAccount,
                Error,
            ],
            Self::Passkey => &[Success, PasskeyRefused, NoAccount, Error],
        }
    }
}

/// Every way to log in.
pub(super) const LOGINS: &[(LoginSite, LoginMethod)] = &[
    (LoginSite::Admin, LoginMethod::Code),
    (LoginSite::Admin, LoginMethod::Passkey),
    (LoginSite::Tally, LoginMethod::Code),
    (LoginSite::Tally, LoginMethod::Passkey),
    (LoginSite::MemberSettings, LoginMethod::Code),
];

/// Note how an attempt to log in went: `Ok(Err(_))` was refused, and `Err` failed.
pub fn note_login<T, E>(
    site: LoginSite,
    method: LoginMethod,
    outcome: &Result<Result<T, LoginResult>, E>,
) {
    let result = match outcome {
        Ok(Ok(_)) => LoginResult::Success,
        Ok(Err(refused)) => *refused,
        Err(_) => LoginResult::Error,
    };
    emit(Event::Login {
        site,
        method,
        result,
    });
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attendance {
    pub location_id: String,
    pub method: Method,
    pub kind: Kind,
    /// The member who did it themselves: left out for a guest, and when an admin did it
    /// for them. Only ever counted ([`super::active`]), never shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person_id: Option<String>,
}

/// Where someone signed in or out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Kiosk,
    Tally,
    /// An admin, on the admin site or through MCP.
    Admin,
    /// The member, from an emailed edit link.
    EditLink,
    /// Nobody: it was closed for them after 30 days ([`crate::period_auto_close`]).
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Member,
    Guest,
}

/// The name a value has in the log, for use as a label.
pub(crate) fn label<T: Serialize>(value: T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        // Only fieldless enums are labels, and they always serialize to their name.
        other => unreachable!("not a label: {other:?}"),
    }
}

#[derive(Serialize)]
struct Line<'a> {
    log_type: &'static str,
    #[serde(flatten)]
    event: &'a Event,
}

fn to_line(event: &Event) -> serde_json::Result<String> {
    serde_json::to_string(&Line {
        log_type: "metric",
        event,
    })
}

tokio::task_local! {
    static CAPTURED: Arc<Mutex<Vec<Event>>>;
}

/// Log an event, when running as a Lambda: only there does anything read them.
pub fn emit(event: Event) {
    static ON_LAMBDA: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("AWS_LAMBDA_FUNCTION_NAME").is_some());
    if CAPTURED
        .try_with(|events| events.lock().unwrap().push(event.clone()))
        .is_ok()
        || !*ON_LAMBDA
    {
        return;
    }
    match to_line(&event) {
        Ok(line) => println!("{line}"),
        Err(e) => tracing::error!("Failed to serialize a metric event: {e}"),
    }
}

/// Run `f`, returning the events it emitted instead of logging them. For tests.
pub async fn capture<F: Future>(f: F) -> (F::Output, Vec<Event>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let output = CAPTURED.scope(events.clone(), f).await;
    let events = std::mem::take(&mut *events.lock().unwrap());
    (output, events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_is_one_flat_line() {
        let event = Event::SignOut(Attendance {
            location_id: "unit-a".into(),
            method: Method::EditLink,
            kind: Kind::Member,
            person_id: Some("alice".into()),
        });
        assert_eq!(
            to_line(&event).unwrap(),
            r#"{"log_type":"metric","event":"sign_out","location_id":"unit-a","method":"edit_link","kind":"member","person_id":"alice"}"#
        );
    }
}
