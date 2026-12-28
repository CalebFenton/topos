use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Message};
use lettre::{AsyncSmtpTransport, AsyncTransport as _, Tokio1Executor};
use tokio::time::timeout;
use topos_api::{Problem, ProblemType};

#[derive(Clone, Debug)]
pub struct Mail {
    from: Mailbox,
    /// `None` logs messages instead of sending over SMTP.
    smtp: Option<AsyncSmtpTransport<Tokio1Executor>>,
    /// Timeout for `test_connection`; `send` allows 3x because `lettre` only bounds connect.
    patience: Duration,
}

impl Mail {
    /// `url` is `smtp://...`, `smtps://...` for TLS, or `log`.
    pub fn new(
        url: &str,
        from: Mailbox,
        patience: Duration,
    ) -> Result<Self, lettre::transport::smtp::Error> {
        let smtp = if url == "log" {
            None
        } else {
            Some(AsyncSmtpTransport::<Tokio1Executor>::from_url(url)?.build())
        };
        Ok(Self {
            from,
            smtp,
            patience,
        })
    }

    pub async fn check(&self) -> Result<(), Problem> {
        let Some(smtp) = &self.smtp else {
            return Ok(());
        };
        let reason = match timeout(self.patience, smtp.test_connection()).await {
            Ok(Ok(true)) => return Ok(()),
            Ok(Ok(false)) => "it refused a connection".to_owned(),
            Ok(Err(error)) => format!("{error:?}"),
            Err(_) => "it says nothing".to_owned(),
        };
        tracing::error!(reason, "the mail server does not answer");
        let detail = "Topos cannot send mail now. Try again in a minute.";
        Err(Problem::new(ProblemType::Unavailable, detail))
    }

    /// Send plain-text mail; returns `false` on build, SMTP, or timeout error (logged).
    pub async fn send(&self, to: &str, subject: &str, text: String) -> bool {
        let Some(smtp) = &self.smtp else {
            tracing::warn!(to, subject, text, "a mail, because TOPOS_MAIL_URL is `log`");
            return true;
        };
        let mail = match self.written(to, subject, text) {
            Ok(mail) => mail,
            Err(reason) => {
                tracing::error!(reason, "a mail that cannot be sent");
                return false;
            }
        };
        let reason = match timeout(self.patience * 3, smtp.send(mail)).await {
            Ok(Ok(_)) => return true,
            Ok(Err(error)) => format!("{error:?}"),
            Err(_) => "the mail server took too long".to_owned(),
        };
        tracing::error!(reason, "a mail was not sent");
        false
    }

    fn written(&self, to: &str, subject: &str, text: String) -> Result<Message, String> {
        let to = to
            .parse()
            .map_err(|error| format!("its address: {error}"))?;
        let mail = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, to))
            .subject(subject)
            .header(ContentType::TEXT_PLAIN);
        mail.body(text).map_err(|error| error.to_string())
    }
}
