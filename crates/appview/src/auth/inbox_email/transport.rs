//! Only Inbox mail uses this relay. Account mail belongs to the PDS.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, ensure};
use atproto_identity::validation::{is_valid_hostname, validate_service_endpoint};
use lettre::message::{Mailbox, header::ContentType};
use lettre::{Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use url::Url;

use super::Mailer;

const SEND_TIMEOUT: Duration = Duration::from_secs(12);

pub(super) fn load(path: &Path, origin: &str) -> anyhow::Result<Relay> {
    let url = crate::config::read_protected_config(&path.join("smtp-url"))?;
    let sender = crate::config::read_protected_config(&path.join("sender"))?;
    Relay::new(
        std::str::from_utf8(&url).context("invalid Inbox SMTP URL")?,
        std::str::from_utf8(&sender).context("invalid Inbox sender")?,
        origin,
    )
}

pub(super) struct Relay {
    smtp: AsyncSmtpTransport<Tokio1Executor>,
    sender: Mailbox,
    origin: String,
}

impl Relay {
    fn new(smtp_url: &str, sender: &str, origin: &str) -> anyhow::Result<Self> {
        let smtp = transport(smtp_url).context("invalid Inbox SMTP configuration")?;
        ensure!(!sender.contains(char::is_control), "invalid Inbox sender");
        let sender = sender.parse().ok().context("invalid Inbox sender")?;
        ensure!(
            validate_service_endpoint(origin).is_ok()
                && Url::parse(origin).is_ok_and(|url| {
                    url.scheme() == "https" && url.port().is_none() && url.origin().ascii_serialization() == origin
                }),
            "invalid Inbox link origin"
        );
        Ok(Self {
            smtp,
            sender,
            origin: origin.to_owned(),
        })
    }

    pub(super) async fn check(&self) -> anyhow::Result<()> {
        let connected = tokio::time::timeout(SEND_TIMEOUT, self.smtp.test_connection()).await;
        ensure!(matches!(connected, Ok(Ok(true))), "Inbox SMTP check failed");
        Ok(())
    }

    fn verification(&self, address: &str, code: &str) -> Result<Message, ()> {
        if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(());
        }
        self.message(
            address,
            "Confirm your Motet Inbox email",
            format!(
                "Your Motet Inbox code is {code}.\n\n\
                 Enter it in Settings to turn on daily Inbox email.\n\
                 It expires in 15 minutes and cannot sign you in.\n\n\
                 If you did not request this code, ignore this email.\n"
            ),
        )
    }

    fn reminder(&self, address: &str) -> Result<Message, ()> {
        let origin = &self.origin;
        self.message(
            address,
            "Your Motet Inbox",
            format!(
                "You have unread public posts in your Motet Inbox.\n\
                 {origin}/inbox\n\n\
                 Turn off daily reminders in Settings:\n\
                 {origin}/settings#notifications\n"
            ),
        )
    }

    fn message(&self, address: &str, subject: &'static str, body: String) -> Result<Message, ()> {
        if address.contains(char::is_control) {
            return Err(());
        }
        let recipient = address.parse::<Address>().map_err(|_| ())?;
        Message::builder()
            .from(self.sender.clone())
            .to(recipient.into())
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
            .map_err(|_| ())
    }

    async fn send(&self, message: Message) -> Result<(), ()> {
        // Bound the whole exchange, including DNS. The relay may already have accepted
        // the message when we time out. Never retry or expose its response.
        tokio::time::timeout(SEND_TIMEOUT, self.smtp.send(message))
            .await
            .map_err(|_| ())?
            .map(|_| ())
            .map_err(|_| ())
    }
}

#[async_trait::async_trait]
impl Mailer for Relay {
    async fn verify(&self, address: &str, code: &str) -> Result<(), ()> {
        self.send(self.verification(address, code)?).await
    }

    async fn remind(&self, address: &str) -> Result<(), ()> {
        self.send(self.reminder(address)?).await
    }
}

fn transport(value: &str) -> Option<AsyncSmtpTransport<Tokio1Executor>> {
    let url = Url::parse(value).ok()?;
    // Lettre also accepts cleartext, optional STARTTLS and a path that overrides EHLO.
    if url.as_str() != value
        || !url.domain().is_some_and(is_valid_hostname)
        || !credential(url.username())
        || !url.password().is_some_and(credential)
        || !matches!(url.path(), "" | "/")
        || url.fragment().is_some()
        || !matches!(
            (url.scheme(), url.port(), url.query()),
            ("smtps", None | Some(1..), None) | ("smtp", Some(587), Some("tls=required"))
        )
    {
        return None;
    }
    let builder = AsyncSmtpTransport::<Tokio1Executor>::from_url(value).ok()?;
    Some(builder.timeout(Some(SEND_TIMEOUT)).build())
}

fn credential(value: &str) -> bool {
    // Lettre decodes both fields. Reject malformed escapes and controls, including
    // NUL, the separator between fields in SMTP AUTH PLAIN.
    !value.is_empty()
        && value.split('%').skip(1).all(|part| {
            part.get(..2)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .is_some_and(|byte| !byte.is_ascii_control())
        })
}

#[cfg(test)]
mod tests;
