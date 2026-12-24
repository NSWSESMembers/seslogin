//! AWS SES implementation of [`crate::mail::Handler`].
//!
//! Not to be confused with [`crate::ses_api`], which talks to the *State Emergency
//! Service* headquarters system. "SES" here is Amazon Simple Email Service.

use anyhow::{Context, Result};
use aws_sdk_ses::Client;
use aws_sdk_ses::types::{Body, Content, Destination, Message, MessageTag};

use crate::mail::{self, EmailKind, FROM, REPLY_TO};
use crate::metrics::events::{self, Event, SendResult};
use crate::metrics::ses_events::{KIND_TAG, SERVICE_TAG};

pub struct Mailer {
    client: Client,
}

impl Mailer {
    pub async fn new() -> Self {
        let config = crate::aws_config_loader().load().await;
        Self {
            client: Client::new(&config),
        }
    }

    async fn try_send(&self, kind: EmailKind, to: &str, subject: &str, body: Body) -> Result<()> {
        let to = mail::resolve_recipient(to);
        let destination = Destination::builder().to_addresses(to.clone()).build();
        let subject_content = Content::builder().data(subject).charset("UTF-8").build()?;
        let message = Message::builder()
            .subject(subject_content)
            .body(body)
            .build();
        let output = self
            .client
            .send_email()
            .destination(destination)
            .message(message)
            .source(FROM)
            .reply_to_addresses(REPLY_TO.to_string())
            .set_tags(Some(tags(kind)?))
            .send()
            .await
            .with_context(|| format!("failed to send email to {}", to))?;
        // The message ID is what SES's delivery events (`infra/ses_events.tf`) carry,
        // and the recipient's `Message-ID` header holds it too, as
        // `<id@ap-southeast-2.amazonses.com>`, so their mail admins can trace it.
        tracing::info!(
            email = %crate::db::email_key(&to), subject, ?kind, message_id = output.message_id(),
            "SES accepted email"
        );
        Ok(())
    }

    /// Send a message and count it.
    async fn send(&self, kind: EmailKind, to: &str, subject: &str, body: Body) -> Result<()> {
        let result = self.try_send(kind, to, subject, body).await;
        events::emit(Event::Email {
            kind,
            result: match result {
                Ok(()) => SendResult::Accepted,
                Err(_) => SendResult::Failed,
            },
        });
        result
    }
}

/// What the message's delivery events will say about it: its kind, and the Lambda that
/// sent it (nothing, when it wasn't one).
fn tags(kind: EmailKind) -> Result<Vec<MessageTag>> {
    let mut tags = vec![(KIND_TAG, events::label(kind))];
    if let Ok(function) = std::env::var("AWS_LAMBDA_FUNCTION_NAME") {
        tags.push((SERVICE_TAG, function));
    }
    tags.into_iter()
        .map(|(name, value)| Ok(MessageTag::builder().name(name).value(value).build()?))
        .collect()
}

impl mail::Handler for Mailer {
    async fn send_plain_text(
        &self,
        kind: EmailKind,
        to: &str,
        subject: &str,
        content: &str,
    ) -> Result<()> {
        let text = Content::builder().data(content).charset("UTF-8").build()?;
        self.send(kind, to, subject, Body::builder().text(text).build())
            .await
    }

    async fn send_multipart(
        &self,
        kind: EmailKind,
        to: &str,
        subject: &str,
        html: &str,
        text: &str,
    ) -> Result<()> {
        let html = Content::builder().data(html).charset("UTF-8").build()?;
        let text = Content::builder().data(text).charset("UTF-8").build()?;
        self.send(
            kind,
            to,
            subject,
            Body::builder().html(html).text(text).build(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SES refuses a message whose tags hold anything else.
    #[test]
    fn every_kind_is_a_valid_tag() {
        for kind in EmailKind::ALL {
            let tags = tags(*kind).unwrap();
            assert_eq!(tags[0].name(), KIND_TAG);
            assert!(
                tags[0]
                    .value()
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            );
        }
    }
}
