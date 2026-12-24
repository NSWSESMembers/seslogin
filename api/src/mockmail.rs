//! In-process implementation of [`crate::mail::Handler`] that logs the message
//! instead of sending it.
//!
//! This is what makes the email-code login flow usable with no AWS account: the
//! code is printed in the API's own log, so you can paste it into the browser.
//! Set `MOCK_MAIL_DIR` to also drop each message into a file there — handy for
//! HTML emails, which are unreadable in a log line.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::mail::{self, EmailKind};

/// Directory to additionally write each message to, one file per message.
pub const DIR_VAR: &str = "MOCK_MAIL_DIR";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email {
    pub kind: EmailKind,
    pub to: String,
    pub subject: String,
    /// The HTML when `html`, otherwise the plain text.
    pub body: String,
    pub html: bool,
    /// The plain-text alternative an HTML message carries; `None` for plain text.
    pub text: Option<String>,
}

/// Clones share one log, so a caller can read what the app's copy sent.
#[derive(Default, Clone)]
pub struct Handler {
    sent: Arc<Mutex<Vec<Email>>>,
    dir: Option<PathBuf>,
}

impl Handler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Honours [`DIR_VAR`]; falls back to logging only.
    pub fn from_env() -> Self {
        let dir = std::env::var_os(DIR_VAR)
            .map(PathBuf::from)
            .filter(|d| !d.as_os_str().is_empty());
        if let Some(dir) = &dir {
            tracing::info!("mock mail: also writing messages to {}", dir.display());
        }
        Self {
            sent: Arc::default(),
            dir,
        }
    }

    /// Every message sent so far, oldest first.
    pub fn sent(&self) -> Vec<Email> {
        self.sent.lock().expect("mockmail lock").clone()
    }

    pub fn clear(&self) {
        self.sent.lock().expect("mockmail lock").clear();
    }

    /// `text` is the plain-text alternative of an HTML message, or `None` for a
    /// plain-text one (whose text is `body`).
    fn record(
        &self,
        kind: EmailKind,
        to: &str,
        subject: &str,
        body: &str,
        text: Option<&str>,
    ) -> Result<()> {
        let to = mail::resolve_recipient(to);
        let html = text.is_some();
        // The text part when there is one: it's what a person can read in a log.
        let readable = text.unwrap_or(body);
        tracing::info!(
            "mock mail ({kind:?}) to {to}: {subject}\n--- begin message ---\n{readable}\n--- end message ---"
        );
        let email = Email {
            kind,
            to,
            subject: subject.to_string(),
            body: body.to_string(),
            html,
            text: text.map(str::to_string),
        };
        // One lock for the whole append, so the filename index and the vector
        // position can't disagree when two sends race.
        let mut sent = self.sent.lock().expect("mockmail lock");
        if let Some(dir) = &self.dir {
            // Best-effort would hide a typo'd MOCK_MAIL_DIR, and nothing here is on a
            // path where failing to write is better than saying so.
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            let stem = format!("{:04}-{}", sent.len(), slug(subject));
            let mut files = vec![(if html { "html" } else { "txt" }, &email.body)];
            if let Some(text) = &email.text {
                files.push(("txt", text));
            }
            for (ext, content) in files {
                let path = dir.join(format!("{stem}.{ext}"));
                std::fs::write(
                    &path,
                    format!("To: {}\nSubject: {}\n\n{content}", email.to, email.subject),
                )
                .with_context(|| format!("writing {}", path.display()))?;
            }
        }
        sent.push(email);
        Ok(())
    }
}

/// Filesystem-safe fragment of a subject line, for the per-message filename.
fn slug(subject: &str) -> String {
    let s: String = subject
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_lowercase();
    s.chars().take(40).collect()
}

impl mail::Handler for Handler {
    async fn send_plain_text(
        &self,
        kind: EmailKind,
        to: &str,
        subject: &str,
        content: &str,
    ) -> Result<()> {
        self.record(kind, to, subject, content, None)
    }

    async fn send_multipart(
        &self,
        kind: EmailKind,
        to: &str,
        subject: &str,
        html: &str,
        text: &str,
    ) -> Result<()> {
        self.record(kind, to, subject, html, Some(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::Handler as _;

    #[tokio::test]
    async fn records_what_was_sent() {
        let m = Handler::new();
        m.send_plain_text(
            EmailKind::LoginCode,
            "a@example.com",
            "Your SESLogin login code",
            "123456",
        )
        .await
        .unwrap();
        assert_eq!(
            m.sent(),
            vec![Email {
                kind: EmailKind::LoginCode,
                to: "a@example.com".into(),
                subject: "Your SESLogin login code".into(),
                body: "123456".into(),
                html: false,
                text: None,
            }]
        );
    }

    #[tokio::test]
    async fn records_the_text_part_of_a_multipart_message() {
        let m = Handler::new();
        m.send_multipart(
            EmailKind::LoginCode,
            "a@example.com",
            "Hi",
            "<p>Hi</p>",
            "Hi",
        )
        .await
        .unwrap();
        let sent = m.sent();
        assert!(sent[0].html);
        assert_eq!(sent[0].body, "<p>Hi</p>");
        assert_eq!(sent[0].text.as_deref(), Some("Hi"));
    }

    #[test]
    fn slug_is_filename_safe() {
        let s = slug("SESLogin Summary — 2026-09-02");
        assert!(
            s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "unexpected characters in {s:?}"
        );
        assert!(s.starts_with("seslogin-summary"), "{s:?}");
    }
}
