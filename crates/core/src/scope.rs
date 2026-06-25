//! 管理隔离护栏（spec §8）：判定一个种子是否在 autopt 管理范围内。

use serde::{Deserialize, Serialize};

use crate::model::tags;

/// 一个种子的最小可判定快照（与 downloader::DlTorrent 字段对应，避免 core 依赖 downloader）。
pub struct TorrentRef<'a> {
    pub tags: &'a [String],
    pub save_path: &'a str,
}

/// 管理范围策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ManagementScope {
    /// 只管理带 `autopt` 标签的种子（默认）。
    ByTag,
    /// 只管理保存路径在某前缀下的种子。
    ByPath { prefixes: Vec<String> },
    /// 二者取交集（更严格）。
    ByTagAndPath { prefixes: Vec<String> },
    /// 管理全部（危险）。
    Off,
}

impl Default for ManagementScope {
    fn default() -> Self {
        ManagementScope::ByTag
    }
}

impl ManagementScope {
    pub fn matches(&self, t: &TorrentRef<'_>) -> bool {
        let has_tag = t.tags.iter().any(|x| x == tags::ROOT);
        let in_path = |prefixes: &[String]| prefixes.iter().any(|p| t.save_path.starts_with(p));
        match self {
            ManagementScope::ByTag => has_tag,
            ManagementScope::ByPath { prefixes } => in_path(prefixes),
            ManagementScope::ByTagAndPath { prefixes } => has_tag && in_path(prefixes),
            ManagementScope::Off => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t<'a>(tags: &'a [String], path: &'a str) -> TorrentRef<'a> {
        TorrentRef {
            tags,
            save_path: path,
        }
    }

    #[test]
    fn by_tag() {
        let s = ManagementScope::ByTag;
        assert!(s.matches(&t(&["autopt".into()], "/x")));
        assert!(!s.matches(&t(&["other".into()], "/x")));
        assert!(!s.matches(&t(&[], "/x")));
    }

    #[test]
    fn by_path() {
        let s = ManagementScope::ByPath {
            prefixes: vec!["/downloads/autopt".into()],
        };
        assert!(s.matches(&t(&[], "/downloads/autopt/a")));
        assert!(!s.matches(&t(&[], "/downloads/manual/b")));
    }

    #[test]
    fn by_tag_and_path_is_intersection() {
        let s = ManagementScope::ByTagAndPath {
            prefixes: vec!["/d/autopt".into()],
        };
        assert!(s.matches(&t(&["autopt".into()], "/d/autopt/a")));
        assert!(!s.matches(&t(&["autopt".into()], "/d/other/a")));
        assert!(!s.matches(&t(&[], "/d/autopt/a")));
    }

    #[test]
    fn off_matches_everything() {
        let s = ManagementScope::Off;
        assert!(s.matches(&t(&[], "/anywhere")));
    }

    #[test]
    fn default_is_by_tag() {
        assert_eq!(ManagementScope::default(), ManagementScope::ByTag);
    }
}
