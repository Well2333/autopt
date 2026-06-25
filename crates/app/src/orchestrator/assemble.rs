//! 由下载器实时数据拼装 ManagedView，以及接管(adoption)指令计算（spec §2.1/§5.1/§8）。
//! 纯逻辑，便于测试。

use autopt_core::model::{tags, Discount, ManagedView};
use autopt_core::scope::{ManagementScope, TorrentRef};
use autopt_downloader::DlTorrent;

/// 拼装参数（来自 Prefs）。
pub struct AssembleParams {
    pub scope: ManagementScope,
    pub min_seed_secs: i64,
    pub target_ratio: f64,
}

/// 把一个下载器的实时列表拼装为在管视图（已按 scope 过滤）。
pub fn assemble(list: &[DlTorrent], site_default: &str, p: &AssembleParams) -> Vec<ManagedView> {
    list.iter()
        .filter(|t| {
            p.scope.matches(&TorrentRef {
                tags: &t.tags,
                save_path: &t.save_path,
            })
        })
        .map(|t| to_managed(t, site_default, p))
        .collect()
}

fn to_managed(t: &DlTorrent, site_default: &str, p: &AssembleParams) -> ManagedView {
    let site_id = tags::parse_site(&t.tags).unwrap_or_else(|| site_default.to_string());
    let torrent_id = tags::parse_tid(&t.tags).unwrap_or_default();
    let hnr_satisfied = t.seeding_time >= p.min_seed_secs && t.ratio >= p.target_ratio;
    let protected = t.tags.iter().any(|x| x == tags::PROTECTED);
    let size_gb = t.size as f64 / 1_073_741_824.0;
    ManagedView {
        site_id,
        torrent_id,
        info_hash: t.hash.clone(),
        name: t.name.clone(),
        size_bytes: t.size,
        size_gb,
        save_path: t.save_path.clone(),
        state: t.state.clone(),
        uploaded_bytes: t.uploaded,
        ratio: t.ratio,
        upload_speed: t.upspeed,
        seeding_secs: t.seeding_time,
        // 无状态：缺历史，闲置以 0 计（保守，不误判可回收）。
        idle_secs: 0,
        min_seed_secs: p.min_seed_secs,
        target_ratio: p.target_ratio,
        hnr_satisfied,
        protected,
        // 站点态（free/做种人数）需站点 API 现查，拼装阶段先留空（spec §4.2）。
        discount: Discount::Normal,
        is_free: false,
        free_remaining_secs: 0,
        seeders: 0,
        leechers: 0,
        upload_per_gb: t.uploaded as f64 / size_gb.max(1e-6),
        site_extra: Default::default(),
    }
}

/// 首次自动接管：当启用、列表非空、且无任何 autopt 标签时，返回需打标签的全部 hash。
pub fn first_attach_adoption(list: &[DlTorrent], enabled: bool) -> Option<Vec<String>> {
    if !enabled || list.is_empty() {
        return None;
    }
    let any_managed = list.iter().any(|t| t.tags.iter().any(|x| x == tags::ROOT));
    if any_managed {
        return None;
    }
    Some(list.iter().map(|t| t.hash.clone()).collect())
}

/// 手动一键接管：返回所有「尚无 autopt 标签」的种子 hash。
pub fn manual_adoption(list: &[DlTorrent]) -> Vec<String> {
    list.iter()
        .filter(|t| !t.tags.iter().any(|x| x == tags::ROOT))
        .map(|t| t.hash.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dl(hash: &str, tags: &[&str], path: &str, seeding: i64, ratio: f64) -> DlTorrent {
        DlTorrent {
            hash: hash.into(),
            name: format!("name-{hash}"),
            size: 2 * 1_073_741_824,
            save_path: path.into(),
            state: "seeding".into(),
            uploaded: 1_073_741_824,
            ratio,
            upspeed: 0,
            seeding_time: seeding,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            category: String::new(),
            progress: 1.0,
        }
    }

    fn params() -> AssembleParams {
        AssembleParams {
            scope: ManagementScope::ByTag,
            min_seed_secs: 1000,
            target_ratio: 1.0,
        }
    }

    #[test]
    fn assemble_filters_by_scope_and_parses_tags() {
        let list = vec![
            dl("a", &["autopt", "autopt:mteam", "tid:42"], "/d", 2000, 2.0),
            dl("b", &["manual"], "/d", 5000, 9.0), // 非 autopt，应过滤掉
        ];
        let mv = assemble(&list, "mteam", &params());
        assert_eq!(mv.len(), 1);
        assert_eq!(mv[0].info_hash, "a");
        assert_eq!(mv[0].site_id, "mteam");
        assert_eq!(mv[0].torrent_id, "42");
        assert!(mv[0].hnr_satisfied); // 2000>=1000 且 ratio 2>=1
    }

    #[test]
    fn hnr_not_satisfied_when_short() {
        let list = vec![dl("a", &["autopt"], "/d", 500, 2.0)];
        let mv = assemble(&list, "mteam", &params());
        assert!(!mv[0].hnr_satisfied);
    }

    #[test]
    fn protected_flag_detected() {
        let list = vec![dl("a", &["autopt", "autopt:protected"], "/d", 2000, 2.0)];
        let mv = assemble(&list, "mteam", &params());
        assert!(mv[0].protected);
    }

    #[test]
    fn first_attach_only_when_no_autopt_tags() {
        let none = vec![dl("a", &[], "/d", 0, 0.0), dl("b", &[], "/d", 0, 0.0)];
        assert_eq!(
            first_attach_adoption(&none, true),
            Some(vec!["a".into(), "b".into()])
        );
        // 已有 autopt 标签 -> 不自动接管
        let some = vec![dl("a", &["autopt"], "/d", 0, 0.0), dl("b", &[], "/d", 0, 0.0)];
        assert_eq!(first_attach_adoption(&some, true), None);
        // 未启用
        assert_eq!(first_attach_adoption(&none, false), None);
        // 空列表
        assert_eq!(first_attach_adoption(&[], true), None);
    }

    #[test]
    fn manual_adoption_targets_untagged() {
        let list = vec![
            dl("a", &["autopt"], "/d", 0, 0.0),
            dl("b", &[], "/d", 0, 0.0),
            dl("c", &["other"], "/d", 0, 0.0),
        ];
        assert_eq!(manual_adoption(&list), vec!["b".to_string(), "c".to_string()]);
    }
}
