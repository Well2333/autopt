//! 出站渠道适配器（spec §22）。

use async_trait::async_trait;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::{Notifier, RenderedMessage, Severity};

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("autopt/0.1")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default()
}

fn clamp(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

// ---------- Telegram ----------
pub struct TelegramNotifier {
    id: String,
    client: reqwest::Client,
    token: String,
    chat_ids: Vec<String>,
}

impl TelegramNotifier {
    pub fn new(id: impl Into<String>, token: impl Into<String>, chat_ids: Vec<String>) -> Self {
        TelegramNotifier {
            id: id.into(),
            client: http_client(),
            token: token.into(),
            chat_ids,
        }
    }
}

#[async_trait]
impl Notifier for TelegramNotifier {
    fn id(&self) -> &str {
        &self.id
    }
    async fn send(&self, msg: &RenderedMessage) -> anyhow::Result<()> {
        let url = format!("https://api.telegram.org/bot{}/sendMessage", self.token);
        let text = clamp(&format!("{}\n\n{}", msg.title, msg.body), 3800);
        for chat in &self.chat_ids {
            let resp = self
                .client
                .post(&url)
                .form(&[("chat_id", chat.as_str()), ("text", text.as_str())])
                .send()
                .await?;
            if !resp.status().is_success() {
                let body = resp.text().await.unwrap_or_default();
                anyhow::bail!("Telegram 发送失败 (chat={chat}): {body}");
            }
        }
        Ok(())
    }
}

// ---------- 通用 Webhook ----------
pub struct WebhookNotifier {
    id: String,
    client: reqwest::Client,
    url: String,
}

impl WebhookNotifier {
    pub fn new(id: impl Into<String>, url: impl Into<String>) -> Self {
        WebhookNotifier {
            id: id.into(),
            client: http_client(),
            url: url.into(),
        }
    }
}

#[async_trait]
impl Notifier for WebhookNotifier {
    fn id(&self) -> &str {
        &self.id
    }
    async fn send(&self, msg: &RenderedMessage) -> anyhow::Result<()> {
        self.client
            .post(&self.url)
            .json(msg)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}

// ---------- Bark ----------
pub struct BarkNotifier {
    id: String,
    client: reqwest::Client,
    base: String,
    device_key: String,
}

impl BarkNotifier {
    pub fn new(id: impl Into<String>, base: impl Into<String>, device_key: impl Into<String>) -> Self {
        BarkNotifier {
            id: id.into(),
            client: http_client(),
            base: base.into().trim_end_matches('/').to_string(),
            device_key: device_key.into(),
        }
    }
}

#[async_trait]
impl Notifier for BarkNotifier {
    fn id(&self) -> &str {
        &self.id
    }
    async fn send(&self, msg: &RenderedMessage) -> anyhow::Result<()> {
        let body = serde_json::json!({
            "device_key": self.device_key,
            "title": msg.title,
            "body": msg.body,
        });
        self.client
            .post(format!("{}/push", self.base))
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}

// ---------- ntfy ----------
pub struct NtfyNotifier {
    id: String,
    client: reqwest::Client,
    server: String,
    topic: String,
    token: Option<String>,
}

impl NtfyNotifier {
    pub fn new(
        id: impl Into<String>,
        server: impl Into<String>,
        topic: impl Into<String>,
        token: Option<String>,
    ) -> Self {
        NtfyNotifier {
            id: id.into(),
            client: http_client(),
            server: server.into().trim_end_matches('/').to_string(),
            topic: topic.into(),
            token,
        }
    }
}

#[async_trait]
impl Notifier for NtfyNotifier {
    fn id(&self) -> &str {
        &self.id
    }
    async fn send(&self, msg: &RenderedMessage) -> anyhow::Result<()> {
        // 标题含非 ASCII 时放进正文，避免 HTTP 头编码问题。
        let priority = match msg.severity {
            Severity::Error => "5",
            Severity::Warning => "4",
            Severity::Info => "3",
        };
        let text = format!("{}\n{}", msg.title, msg.body);
        let mut req = self
            .client
            .post(format!("{}/{}", self.server, self.topic))
            .header("Priority", priority)
            .body(text);
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        req.send().await?.error_for_status()?;
        Ok(())
    }
}

// ---------- SMTP ----------
pub struct SmtpNotifier {
    id: String,
    mailer: AsyncSmtpTransport<Tokio1Executor>,
    from: String,
    to: Vec<String>,
}

impl SmtpNotifier {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<String>,
        host: &str,
        port: u16,
        username: String,
        password: String,
        from: String,
        to: Vec<String>,
        starttls: bool,
    ) -> anyhow::Result<Self> {
        let builder = if starttls {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)?
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::relay(host)?
        };
        let mailer = builder
            .port(port)
            .credentials(Credentials::new(username, password))
            .build();
        Ok(SmtpNotifier {
            id: id.into(),
            mailer,
            from,
            to,
        })
    }
}

#[async_trait]
impl Notifier for SmtpNotifier {
    fn id(&self) -> &str {
        &self.id
    }
    async fn send(&self, msg: &RenderedMessage) -> anyhow::Result<()> {
        let mut builder = Message::builder()
            .from(self.from.parse().map_err(|e| anyhow::anyhow!("from 地址非法: {e}"))?)
            .subject(msg.title.clone());
        for addr in &self.to {
            builder = builder.to(addr.parse().map_err(|e| anyhow::anyhow!("to 地址非法: {e}"))?);
        }
        let email = builder.body(msg.body.clone())?;
        self.mailer.send(email).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_set_id() {
        assert_eq!(TelegramNotifier::new("tg", "tok", vec![]).id(), "tg");
        assert_eq!(WebhookNotifier::new("wh", "http://x").id(), "wh");
        assert_eq!(BarkNotifier::new("bk", "https://api.day.app/", "k").id(), "bk");
        assert_eq!(NtfyNotifier::new("nf", "https://ntfy.sh", "t", None).id(), "nf");
    }

    #[test]
    fn clamp_truncates() {
        assert_eq!(clamp("abcdef", 3), "abc…");
        assert_eq!(clamp("ab", 3), "ab");
    }

    #[test]
    fn smtp_builds() {
        let n = SmtpNotifier::new(
            "mail",
            "smtp.example.com",
            587,
            "u".into(),
            "p".into(),
            "a@example.com".into(),
            vec!["b@example.com".into()],
            true,
        );
        assert!(n.is_ok());
    }
}
