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
    ReclaimPreview,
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
            NotifKind::ReclaimPreview => "reclaim_preview",
            NotifKind::ReclaimExecuted => "reclaim_executed",
            NotifKind::Error => "error",
            NotifKind::Warning => "warning",
            NotifKind::Summary => "summary",
        }
    }

    pub fn default_severity(&self) -> Severity {
        match self {
            NotifKind::Error => Severity::Error,
            NotifKind::Warning => Severity::Warning,
            _ => Severity::Info,
        }
    }
}

/// 一个事件类型的元信息（供 WebUI 帮助与默认模板）。
pub struct EventMeta {
    pub id: &'static str,
    pub label: &'static str,
    pub default_title: &'static str,
    pub default_body: &'static str,
    /// 可用变量 (名称, 说明)。
    pub vars: &'static [(&'static str, &'static str)],
}

/// 全部事件类型的注册表（前端通知页据此渲染开关与变量参考）。
pub fn registry() -> Vec<EventMeta> {
    vec![
        EventMeta {
            id: "adopted",
            label: "接管现有种子",
            default_title: "autopt · 接管 {count} 个种子",
            default_body: "在下载器 {downloader} 接管了 {count} 个现有种子并纳入管理。",
            vars: &[("downloader", "下载器名"), ("count", "接管数量")],
        },
        EventMeta {
            id: "torrent_added",
            label: "自动加种",
            default_title: "autopt · 新增做种",
            default_body: "已加种 [{site}:{torrent_id}] {name}（{size_gb}GiB）到 {downloader}。",
            vars: &[
                ("site", "站点"),
                ("torrent_id", "站点种子ID"),
                ("name", "种子名"),
                ("size_gb", "大小GiB"),
                ("downloader", "下载器"),
            ],
        },
        EventMeta {
            id: "torrent_deleted",
            label: "回收删除",
            default_title: "autopt · 已回收种子",
            default_body: "已删除并移除源文件：{name}（{size_gb}GiB）。原因：{reason}。",
            vars: &[("name", "种子名"), ("size_gb", "大小GiB"), ("reason", "原因")],
        },
        EventMeta {
            id: "scan_result",
            label: "扫描结果",
            default_title: "autopt · 扫描完成",
            default_body: "本轮扫描命中 {candidates} 个候选，新增 {added} 个。",
            vars: &[("candidates", "命中候选数"), ("added", "新增数")],
        },
        EventMeta {
            id: "reclaim_preview",
            label: "回收预览(dry-run)",
            default_title: "autopt · 回收预览",
            default_body: "若执行回收将删除 {count} 个种子（dry-run，未真删）：{names}",
            vars: &[("count", "将删数量"), ("names", "名称列表")],
        },
        EventMeta {
            id: "reclaim_executed",
            label: "回收执行(真删)",
            default_title: "autopt · 已执行回收",
            default_body: "已回收 {count} 个种子，释放 {freed_gb}GiB。",
            vars: &[("count", "删除数量"), ("freed_gb", "释放GiB")],
        },
        EventMeta {
            id: "error",
            label: "错误",
            default_title: "autopt · 错误",
            default_body: "[{scope}] {message}",
            vars: &[("scope", "范围"), ("message", "错误信息")],
        },
        EventMeta {
            id: "warning",
            label: "警告",
            default_title: "autopt · 警告",
            default_body: "[{scope}] {message}",
            vars: &[("scope", "范围"), ("message", "警告信息")],
        },
        EventMeta {
            id: "summary",
            label: "定期摘要",
            default_title: "autopt · 概况",
            default_body: "上传 {uploaded} · 分享率 {ratio} · 魔力 {bonus} · 在管 {managed} · 可用 {free}。",
            vars: &[
                ("uploaded", "累计上传"),
                ("ratio", "分享率"),
                ("bonus", "魔力值"),
                ("managed", "在管数"),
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
            assert!(!m.default_title.is_empty() && !m.default_body.is_empty());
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
            NotifKind::ReclaimPreview,
            NotifKind::ReclaimExecuted,
            NotifKind::Error,
            NotifKind::Warning,
            NotifKind::Summary,
        ] {
            assert!(r.iter().any(|m| m.id == k.id()), "缺少 {}", k.id());
        }
    }
}
