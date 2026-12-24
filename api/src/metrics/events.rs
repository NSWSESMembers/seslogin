//! Things that happen in SESLogin that Prometheus counts, beyond what a request's own log
//! line says. Each is logged as one flat JSON line with `log_type` "metric", which
//! [`super::ingest`] counts.
//!
//! Emitting one costs a line of output and can't fail, so no caller waits on it or
//! handles an error. Nothing may be in one that isn't fit for a log: no names, emails or
//! secrets.

use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    SignIn(Attendance),
    /// An open sign-in was closed, however that was done.
    SignOut(Attendance),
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Member,
    Guest,
}

/// The name a value has in the log, for use as a label.
pub(super) fn label<T: Serialize>(value: T) -> String {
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
