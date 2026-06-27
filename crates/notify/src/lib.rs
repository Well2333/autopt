//! autopt 出站通知系统（spec §22）：结构化事件 → 渲染 → 多渠道分发。

pub mod adapters;
pub mod event;
pub mod template;

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use event::{registry, EventMeta, NotifKind, Severity};

/// 一个待分发的结构化事件。
#[derive(Debug, Clone)]
pub struct Notification {
    pub kind: NotifKind,
    pub severity: Severity,
    pub vars: BTreeMap<String, String>,
    pub ts: i64,
}

impl Notification {
    pub fn new(kind: NotifKind, ts: i64) -> Self {
        Notification {
            kind,
            severity: kind.default_severity(),
            vars: BTreeMap::new(),
            ts,
        }
    }

    pub fn var(mut self, k: &str, v: impl Into<String>) -> Self {
        self.vars.insert(k.to_string(), v.into());
        self
    }

    pub fn severity(mut self, s: Severity) -> Self {
        self.severity = s;
        self
    }
}

/// 渲染后的消息（送给各 Notifier）。
#[derive(Debug, Clone, Serialize)]
pub struct RenderedMessage {
    pub kind: String,
    pub severity: Severity,
    pub title: String,
    pub body: String,
    pub vars: BTreeMap<String, String>,
    pub ts: i64,
}

/// 出站渠道抽象。
#[async_trait]
pub trait Notifier: Send + Sync {
    fn id(&self) -> &str;
    async fn send(&self, msg: &RenderedMessage) -> anyhow::Result<()>;
}

/// 某事件类型的路由/模板设置（来自配置）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingSetting {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 路由到哪些渠道 id；空 = 所有启用渠道。
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub min_severity: Severity,
    #[serde(default)]
    pub title_template: Option<String>,
    #[serde(default)]
    pub body_template: Option<String>,
}

fn default_true() -> bool {
    true
}

/// 某事件「未在配置中显式设置」时应采用的路由默认：
/// `enabled` 取该事件在注册表里的默认开关（重要事件默认开、嘈杂事件默认关），
/// 与前端展示保持一致——避免「UI 显示关，后端却照发」。
pub fn default_routing(kind_id: &str) -> RoutingSetting {
    RoutingSetting {
        enabled: event::default_enabled(kind_id),
        ..Default::default()
    }
}

impl Default for RoutingSetting {
    fn default() -> Self {
        RoutingSetting {
            enabled: true,
            channels: vec![],
            min_severity: Severity::Info,
            title_template: None,
            body_template: None,
        }
    }
}

/// 决定一个事件是否发送、发到哪些渠道、渲染成什么内容（纯逻辑，便于测试）。
pub fn decide(
    n: &Notification,
    setting: &RoutingSetting,
    all_channel_ids: &[String],
) -> Option<(RenderedMessage, Vec<String>)> {
    if !setting.enabled || n.severity < setting.min_severity {
        return None;
    }
    let (def_title, def_body) = event::defaults_for(n.kind.id());
    let title_tpl = setting.title_template.clone().unwrap_or(def_title);
    let body_tpl = setting.body_template.clone().unwrap_or(def_body);
    let msg = RenderedMessage {
        kind: n.kind.id().to_string(),
        severity: n.severity,
        title: template::render(&title_tpl, &n.vars),
        body: template::render(&body_tpl, &n.vars),
        vars: n.vars.clone(),
        ts: n.ts,
    };
    let targets: Vec<String> = if setting.channels.is_empty() {
        all_channel_ids.to_vec()
    } else {
        setting
            .channels
            .iter()
            .filter(|c| all_channel_ids.contains(c))
            .cloned()
            .collect()
    };
    if targets.is_empty() {
        return None;
    }
    Some((msg, targets))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<String> {
        vec!["tg".into(), "wh".into()]
    }

    #[test]
    fn disabled_event_not_sent() {
        let n = Notification::new(NotifKind::TorrentAdded, 0);
        let s = RoutingSetting {
            enabled: false,
            ..Default::default()
        };
        assert!(decide(&n, &s, &all()).is_none());
    }

    #[test]
    fn severity_filter() {
        let n = Notification::new(NotifKind::ScanResult, 0); // Info
        let s = RoutingSetting {
            min_severity: Severity::Error,
            ..Default::default()
        };
        assert!(decide(&n, &s, &all()).is_none());
        let err = Notification::new(NotifKind::Error, 0); // Error
        assert!(decide(&err, &s, &all()).is_some());
    }

    #[test]
    fn empty_channels_means_all() {
        let n = Notification::new(NotifKind::TorrentAdded, 0).var("name", "X");
        let (_, targets) = decide(&n, &RoutingSetting::default(), &all()).unwrap();
        assert_eq!(targets, all());
    }

    #[test]
    fn explicit_channel_routing_filtered_to_known() {
        let n = Notification::new(NotifKind::TorrentAdded, 0);
        let s = RoutingSetting {
            channels: vec!["tg".into(), "ghost".into()],
            ..Default::default()
        };
        let (_, targets) = decide(&n, &s, &all()).unwrap();
        assert_eq!(targets, vec!["tg".to_string()]);
    }

    #[test]
    fn renders_default_template() {
        let n = Notification::new(NotifKind::Adopted, 0)
            .var("downloader", "qbit")
            .var("count", "21");
        let (msg, _) = decide(&n, &RoutingSetting::default(), &all()).unwrap();
        assert!(msg.title.contains("21"));
        assert!(msg.body.contains("qbit") && msg.body.contains("21"));
    }

    #[test]
    fn custom_template_overrides() {
        let n = Notification::new(NotifKind::Summary, 0).var("bonus", "46.3");
        let s = RoutingSetting {
            body_template: Some("魔力 {bonus}".into()),
            ..Default::default()
        };
        let (msg, _) = decide(&n, &s, &all()).unwrap();
        assert_eq!(msg.body, "魔力 46.3");
    }
}
