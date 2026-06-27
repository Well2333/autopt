//! 通知事件类型、变量字典与默认模板（spec §22）。

use serde::{Deserialize, Serialize};

/// 严重级（可比较，用于 min_severity 过滤）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Default for Severity {
    fn default() -> Self {
        Severity::Info
    }
}

/// 事件种类。`id()` 为稳定字符串，用作配置键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifKind {
    Adopted,
    TorrentAdded,
    TorrentDeleted,
    ScanResult,
    ReclaimExecuted,
    Error,
    Warning,
    Summary,
}

impl NotifKind {
    pub fn id(&self) -> &'static str {
        match self {
            NotifKind::Adopted => "adopted",
            NotifKind::TorrentAdded => "torrent_added",
            NotifKind::TorrentDeleted => "torrent_deleted",
            NotifKind::ScanResult => "scan_result",
            NotifKind::ReclaimExecuted => "reclaim_executed",
            NotifKind::Error => "error",
            NotifKind::Warning => "warning",
            NotifKind::Summary => "summary",
        }
    }

    /// 事件类型的自然严重级（事件本身的重要程度，非过滤阈值）。
    /// 删除/回收属破坏性操作 → 警告；错误 → 错误；其余例行事件 → 信息。
    pub fn default_severity(&self) -> Severity {
        match self {
            NotifKind::Error => Severity::Error,
            NotifKind::Warning => Severity::Warning,
            NotifKind::TorrentDeleted | NotifKind::ReclaimExecuted => Severity::Warning,
            _ => Severity::Info,
        }
    }
}

/// 一个事件类型的元信息（供 WebUI 帮助与默认模板/默认开关）。
pub struct EventMeta {
    pub id: &'static str,
    pub label: &'static str,
    /// 该事件用途的一句话说明（前端展示在开关旁）。
    pub desc: &'static str,
    /// 默认是否开启推送。例行/嘈杂的事件默认关，重要事件默认开。
    pub default_enabled: bool,
    /// 该事件的自然严重级。
    pub default_severity: Severity,
    pub default_title: &'static str,
    pub default_body: &'static str,
    /// 可用变量 (名称, 说明)。
    pub vars: &'static [(&'static str, &'static str)],
}

/// 全部事件类型的注册表（前端通知页据此渲染开关、默认值与变量参考）。
///
/// 顺序即前端展示顺序：先「日常运行」、再「破坏性」、再「异常」、最后「汇总」。
pub fn registry() -> Vec<EventMeta> {
    use Severity::*;
    vec![
        EventMeta {
            id: "torrent_added",
            label: "自动加种",
            desc: "成功向下载器添加了一个新做种时通知。",
            default_enabled: true,
            default_severity: Info,
            default_title: "autopt · 新增做种",
            default_body: "已加种 {name}（{size_gb} GiB）到下载器 {downloader}。",
            vars: &[
                ("site", "站点"),
                ("torrent_id", "站点种子 ID"),
                ("name", "种子名"),
                ("size_gb", "大小 GiB"),
                ("downloader", "下载器"),
            ],
        },
        EventMeta {
            id: "torrent_deleted",
            label: "回收删除（逐个）",
            desc: "回收策略删除某个种子及其文件时，逐个通知。删除是破坏性操作，默认开启以便知情。",
            default_enabled: true,
            default_severity: Warning,
            default_title: "autopt · 已删除种子",
            default_body: "已删除并移除文件：{name}（{size_gb} GiB）。原因：{reason}。",
            vars: &[("name", "种子名"), ("size_gb", "大小 GiB"), ("reason", "删除原因")],
        },
        EventMeta {
            id: "adopted",
            label: "接管现有种子",
            desc: "手动「接管」把下载器内现有种子纳入 autopt 管理时通知。",
            default_enabled: true,
            default_severity: Info,
            default_title: "autopt · 接管 {count} 个种子",
            default_body: "在下载器 {downloader} 接管了 {count} 个现有种子并纳入管理。",
            vars: &[("downloader", "下载器名"), ("count", "接管数量")],
        },
        EventMeta {
            id: "reclaim_executed",
            label: "回收汇总（批量）",
            desc: "一轮回收结束后的汇总（删了几个、释放多少空间）。与「逐个删除」重复，默认关闭。",
            default_enabled: false,
            default_severity: Warning,
            default_title: "autopt · 回收完成",
            default_body: "本轮回收删除 {count} 个种子，释放 {freed_gb} GiB。",
            vars: &[("count", "删除数量"), ("freed_gb", "释放 GiB")],
        },
        EventMeta {
            id: "scan_result",
            label: "扫描结果",
            desc: "每轮扫描结束后的命中/新增统计。较频繁，默认关闭，需要时再开。",
            default_enabled: false,
            default_severity: Info,
            default_title: "autopt · 扫描完成",
            default_body: "本轮扫描命中 {candidates} 个候选，新增做种 {added} 个。",
            vars: &[("candidates", "命中候选数"), ("added", "新增数")],
        },
        EventMeta {
            id: "error",
            label: "错误",
            desc: "出现错误（登录失败、加种失败、API 异常等）时通知。建议保持开启。",
            default_enabled: true,
            default_severity: Error,
            default_title: "autopt · 错误",
            default_body: "[{scope}] {message}",
            vars: &[("scope", "出错环节"), ("message", "错误信息")],
        },
        EventMeta {
            id: "warning",
            label: "警告",
            desc: "出现需要留意但非致命的情况（如同 IP 风险、配额接近上限）时通知。",
            default_enabled: true,
            default_severity: Warning,
            default_title: "autopt · 警告",
            default_body: "[{scope}] {message}",
            vars: &[("scope", "环节"), ("message", "警告信息")],
        },
        EventMeta {
            id: "summary",
            label: "定期摘要",
            desc: "按设定间隔定期推送账号概况（上传/分享率/魔力/在管/可用）。默认关闭，开启后才需设间隔。",
            default_enabled: false,
            default_severity: Info,
            default_title: "autopt · 概况",
            default_body: "上传 {uploaded} · 分享率 {ratio} · 魔力 {bonus} · 在管 {managed} · 可用 {free}。",
            vars: &[
                ("uploaded", "累计上传"),
                ("ratio", "分享率"),
                ("bonus", "魔力值"),
                ("managed", "在管做种数"),
                ("free", "可用空间"),
            ],
        },
    ]
}

/// 取某事件类型的默认 (title, body) 模板。
pub fn defaults_for(kind_id: &str) -> (String, String) {
    registry()
        .into_iter()
        .find(|m| m.id == kind_id)
        .map(|m| (m.default_title.to_string(), m.default_body.to_string()))
        .unwrap_or_else(|| ("autopt".to_string(), "{message}".to_string()))
}

/// 某事件类型默认是否开启（注册表未收录的未知 id 默认关闭，避免误推）。
pub fn default_enabled(kind_id: &str) -> bool {
    registry()
        .into_iter()
        .find(|m| m.id == kind_id)
        .map(|m| m.default_enabled)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_ordering() {
        assert!(Severity::Error > Severity::Warning);
        assert!(Severity::Warning > Severity::Info);
    }

    #[test]
    fn registry_ids_unique_and_have_defaults() {
        let r = registry();
        let mut ids: Vec<_> = r.iter().map(|m| m.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), r.len(), "事件 id 应唯一");
        for m in &r {
            assert!(!m.default_title.is_empty() && !m.default_body.is_empty() && !m.desc.is_empty());
        }
    }

    #[test]
    fn kind_ids_in_registry() {
        let r = registry();
        for k in [
            NotifKind::Adopted,
            NotifKind::TorrentAdded,
            NotifKind::TorrentDeleted,
            NotifKind::ScanResult,
            NotifKind::ReclaimExecuted,
            NotifKind::Error,
            NotifKind::Warning,
            NotifKind::Summary,
        ] {
            assert!(r.iter().any(|m| m.id == k.id()), "缺少 {}", k.id());
        }
    }

    #[test]
    fn default_enabled_matches_registry() {
        assert!(default_enabled("error")); // 重要 → 默认开
        assert!(!default_enabled("scan_result")); // 嘈杂 → 默认关
        assert!(!default_enabled("summary")); // 默认关
        assert!(!default_enabled("nonexistent")); // 未知 → 默认关
    }

    #[test]
    fn destructive_events_are_warning() {
        assert_eq!(NotifKind::TorrentDeleted.default_severity(), Severity::Warning);
        assert_eq!(NotifKind::ReclaimExecuted.default_severity(), Severity::Warning);
        assert_eq!(NotifKind::TorrentAdded.default_severity(), Severity::Info);
    }
}
