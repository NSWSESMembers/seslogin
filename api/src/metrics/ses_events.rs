//! What happened to our emails after Amazon SES took them, from the delivery events it
//! logs (`infra/ses_events.tf`).
//!
//! The events hold recipients' addresses. Nothing of an event is kept but its type and the
//! tags `sesmail` put on the message.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::events::label;
use crate::mail::EmailKind;

/// The log group the events are in.
pub(super) const LOG_GROUP: &str = "/aws/events/seslogin-ses-events";

/// The message tag naming its [`EmailKind`].
pub(crate) const KIND_TAG: &str = "email_kind";
/// The message tag naming the Lambda that sent it.
pub(crate) const SERVICE_TAG: &str = "service";

/// Every environment's mail is in the one log group, and test isn't counted.
const TEST_SERVICE: &str = "seslogin-test-api";

/// The outcomes counted, by SES's `eventType`. A bounce is one of two.
pub(super) const OUTCOMES: &[&str] = &[
    "delivered",
    "bounced",
    "soft_bounced",
    "complained",
    "rejected",
    "delayed",
    "rendering_failed",
];

/// The parts of an event read, as EventBridge delivers it.
#[derive(Deserialize)]
pub(super) struct SesEvent {
    detail: Detail,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Detail {
    event_type: String,
    mail: Mail,
    bounce: Option<Bounce>,
}

#[derive(Deserialize)]
struct Mail {
    #[serde(default)]
    tags: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bounce {
    bounce_type: String,
}

impl SesEvent {
    fn tag(&self, name: &str) -> Option<&str> {
        self.detail.mail.tags.get(name)?.first().map(String::as_str)
    }

    /// The email's kind and what happened to it, or `None` for one not counted: sent from
    /// test, or by something that isn't a Lambda of ours.
    pub(super) fn counted(&self) -> Option<(String, &'static str)> {
        if self.tag(SERVICE_TAG)? == TEST_SERVICE {
            return None;
        }
        let kind = self.tag(KIND_TAG)?;
        let kind = EmailKind::ALL
            .iter()
            .map(|known| label(*known))
            .find(|known| known == kind)
            // Sent by a newer version than this.
            .unwrap_or_else(|| "other".to_owned());
        let outcome = match self.detail.event_type.as_str() {
            "Delivery" => "delivered",
            "Bounce" => match &self.detail.bounce {
                // The address doesn't work. Others (a full mailbox) may pass.
                Some(bounce) if bounce.bounce_type == "Permanent" => "bounced",
                _ => "soft_bounced",
            },
            "Complaint" => "complained",
            "Reject" => "rejected",
            "DeliveryDelay" => "delayed",
            "Rendering Failure" => "rendering_failed",
            _ => return None,
        };
        Some((kind, outcome))
    }
}
