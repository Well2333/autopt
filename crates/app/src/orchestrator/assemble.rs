//! 由下载器实时数据拼装 ManagedView，以及接管(adoption)指令计算（spec §2.1/§5.1/§8）。
//! 纯逻辑，便于测试。

use autopt_core::model::{tags, Discount, ManagedView};
use autopt_core::scope::{ManagementScope, TorrentRef};
use autopt_downloader::DlTorrent;
use autopt_site::SiteAdapter;
use std::collections::HashSet;

/// 拼装参数（来自 Prefs）。
pub struct AssembleParams {
    pub scope: ManagementScope,
    pub min_seed_secs: i64,
    pub target_ratio: f64,
    /// 当前账号站点 tracker 命中的种子 hash 集合。
    /// 命中 scope 后仍须命中这里，防一个下载器混挂多站时误管。
    pub same_site_hashes: HashSet<String>,
}

/// 把一个下载器的实时列表拼装为在管视图（已按 scope 过滤）。
/// `site` 提供站点专属的「官方组名称识别」兜底（CLAUDE.md §9 注入，替代原 core 硬编码）。
pub fn assemble(
    list: &[DlTorrent],
    site_default: &str,
    p: &AssembleParams,
    site: &dyn SiteAdapter,
) -> Vec<ManagedView> {
    list.iter()
        .filter(|t| {
            p.scope.matches(&TorrentRef {
                tags: &t.tags,
                save_path: &t.save_path,
            }) && p.same_site_hashes.contains(&t.hash)
        })
        .map(|t| to_managed(t, site_default, p, site))
        .collect()
}

/// 单位空间累计上传量（GiB/GiB，等价于 uploaded_bytes / size_bytes）。
/// 两边必须保持同一字节单位；若先只把分母换成 GiB，会把结果放大 2^30 倍并让回收价值永久封顶。
fn upload_per_gb(uploaded_bytes: u64, size_bytes: u64) -> f64 {
    if size_bytes == 0 {
        return 0.0;
    }
    uploaded_bytes as f64 / size_bytes as f64
}

fn to_managed(
    t: &DlTorrent,
    site_default: &str,
    p: &AssembleParams,
    site: &dyn SiteAdapter,
) -> ManagedView {
    let site_id = tags::parse_site(&t.tags).unwrap_or_else(|| site_default.to_string());
    // torrent_id 由**种子文件 comment**（m-team 自带 tid，纯数字优先）派生，老种回退 `tid:` 标签。
    let torrent_id = tags::resolve_tid(&t.comment, &t.tags).unwrap_or_default();
    let hnr_satisfied = t.seeding_time >= p.min_seed_secs && t.ratio >= p.target_ratio;
    let protected = t.tags.iter().any(|x| x == tags::PROTECTED);
    // 打了 autopt:partial(关了高可用文件)的种永久不完整→站点判 0 魔力,回收/槽排名按零魔力对待。
    let magic_eligible = t.progress >= 1.0 && !t.tags.iter().any(|x| x == tags::PARTIAL);
    let upload_intent = t.tags.iter().any(|x| x == tags::UPLOAD);
    let now = crate::util::now_secs();
    let idle_secs = if t.last_activity > 0 {
        now.saturating_sub(t.last_activity)
    } else {
        0
    };
    let size_gb = t.size as f64 / 1_073_741_824.0;
    // 暴露「可筛选」的 autopt 标签给 WebUI（折扣档/保护/限速/强制/队列绕过），供用户点击组合筛选。
    // 只暴露有意义的类别标签，过滤掉 root/site/acct/tid 等噪声。
    let filter_tags: Vec<&str> = t
        .tags
        .iter()
        .map(|s| s.as_str())
        .filter(|x| {
            x.starts_with("dlrate_")
                || matches!(
                    *x,
                    "autopt:protected" | "autopt:throttled" | "autopt:dlforce" | "autopt:forced" | "autopt:queue-held"
                )
        })
        .collect();
    let mut site_extra: std::collections::BTreeMap<String, serde_json::Value> = Default::default();
    site_extra.insert("tags".into(), serde_json::json!(filter_tags));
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
        completed_age_secs: (t.completed_at > 0).then(|| now.saturating_sub(t.completed_at).max(0)),
        added_at: t.added_on,
        // qBit last_activity 是真实最后传输时刻；缺失时保守按 0，不误判冷种。
        idle_secs,
        min_seed_secs: p.min_seed_secs,
        target_ratio: p.target_ratio,
        hnr_satisfied,
        protected,
        // free/折扣需站点 API 现查，拼装阶段先留空（spec §4.2）。
        discount: Discount::Normal,
        is_free: false,
        free_remaining_secs: 0,
        // 做种/下载人数：用下载器从 tracker 汇报的集群人数作**兜底**（接管的已有种无站点数据时据此算稀缺度）；
        // 有 tid 的种子稍后会被站点缓存覆盖为权威值。
        seeders: t.seeders,
        leechers: t.leechers,
        upload_per_gb: upload_per_gb(t.uploaded, t.size),
        // 官方种识别兜底：由站点适配器按其命名规则判断（接管种无 tid→无站点 official，否则漏官方加成被低估）。
        // 站点缓存的 official 优先级更高，会覆盖本兜底。
        official: site.official_from_name(&t.name),
        // 种龄拼装阶段未知(无站点发布时间);有 tid 的种由 get_site 覆盖,接管老种留 0=成熟(时间因子不惩罚)。
        age_secs: 0,
        magic_eligible,
        upload_intent,
        bonus_intent: t.tags.iter().any(|x| x == tags::BONUS),
        progress: t.progress,
        // 下载已被 autopt 停载(THROTTLED 1B/s 限速)或暂停/停止态 → 未完成也可回收(付费止损/免费到期清理
        // 依赖);否则未完成=活跃下载中,回收侧免死(绝不删半成品白丢已下字节)。
        download_halted: t.tags.iter().any(|x| x == tags::THROTTLED) || {
            let s = t.state.to_ascii_lowercase();
            ((s.contains("paus") || s.contains("stop"))
                && !t.tags.iter().any(|x| x == tags::QUEUE_HELD)) || s.contains("error")
        },
        site_extra,
    }
}

/// 统计「同站但非 autopt 托管」（用户自有）的种子：tracker 命中本站、且无 autopt 根标签。
/// 这些种子**绝不**被 autopt 修改/删除、其体积**不计入** autopt 容量；但它们在站点照常
/// 做种、计入魔力与 50 做种上限，故选种时需把它们算作已占用的做种额度。
/// 返回 (数量, 总体积字节)。
pub fn nonmanaged_same_site(
    list: &[DlTorrent],
    same_site_hashes: &HashSet<String>,
) -> (usize, u64) {
    list.iter()
        .filter(|t| same_site_hashes.contains(&t.hash))
        .filter(|t| !t.tags.iter().any(|x| x == tags::ROOT))
        .fold((0usize, 0u64), |(n, sz), t| (n + 1, sz + t.size))
}

/// 把同站非托管种构造成**只读公式视图**。它们永远不会进入删除候选，但必须参与账号级
/// A/P/B 组合计算；否则官方池外层 sqrt 的基线和基础前 50 都会算错。
pub fn nonmanaged_same_site_views(
    list: &[DlTorrent],
    site_default: &str,
    p: &AssembleParams,
    site: &dyn SiteAdapter,
) -> Vec<ManagedView> {
    list.iter()
        .filter(|t| p.same_site_hashes.contains(&t.hash))
        .filter(|t| !t.tags.iter().any(|x| x == tags::ROOT))
        .map(|t| to_managed(t, site_default, p, site))
        .collect()
}

/// 手动一键接管：仅返回「属于本站 tracker」且尚无 autopt 标签的种子 hash。
pub fn manual_adoption(list: &[DlTorrent], same_site_hashes: &HashSet<String>) -> Vec<String> {
    list.iter()
        .filter(|t| same_site_hashes.contains(&t.hash))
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
            completed_at: 0,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            category: String::new(),
            progress: 1.0,
            tracker: "https://tracker.m-team.cc/announce".into(),
            comment: String::new(),
            seeders: 0,
            leechers: 0,
            added_on: 0,
            last_activity: 0,
            dlspeed: 0,
            time_active: 0,
            downloaded: 0,
            download_limit: None,
            availability: -1.0,
            seen_complete: 0,
        }
    }

    fn params() -> AssembleParams {
        AssembleParams {
            scope: ManagementScope::ByTag,
            min_seed_secs: 1000,
            target_ratio: 1.0,
            same_site_hashes: [
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "managed".to_string(),
            ]
            .into_iter()
            .collect(),
        }
    }

    /// 测试用站点适配器（m-team 官方组识别规则），供 assemble 注入。
    fn site() -> autopt_site::mteam::MTeamAdapter {
        autopt_site::mteam::MTeamAdapter::new("test-key").expect("build test adapter")
    }

    #[test]
    fn upload_per_gb_uses_matching_byte_units() {
        let gib = 1_073_741_824;
        assert_eq!(upload_per_gb(0, 2 * gib), 0.0);
        assert!((upload_per_gb(gib, 2 * gib) - 0.5).abs() < 1e-12);
        assert!((upload_per_gb(3 * gib, 2 * gib) - 1.5).abs() < 1e-12);
        assert_eq!(upload_per_gb(gib, 0), 0.0);
    }

    #[test]
    fn assemble_filters_by_scope_and_parses_tags() {
        let list = vec![
            dl("a", &["autopt", "autopt:mteam", "tid:42"], "/d", 2000, 2.0),
            dl("b", &["manual"], "/d", 5000, 9.0), // 非 autopt，应过滤掉
        ];
        let mv = assemble(&list, "mteam", &params(), &site());
        assert_eq!(mv.len(), 1);
        assert_eq!(mv[0].info_hash, "a");
        assert_eq!(mv[0].site_id, "mteam");
        assert_eq!(mv[0].torrent_id, "42");
        assert!(mv[0].hnr_satisfied); // 2000>=1000 且 ratio 2>=1
    }

    #[test]
    fn torrent_id_from_comment_then_tid_fallback() {
        // 新种：comment=纯数字 tid、无 tid: 标签 → torrent_id 取 comment。
        let mut t = dl("a", &["autopt", "autopt:mteam"], "/d", 2000, 2.0);
        t.comment = "1202558".into();
        let mv = assemble(&[t], "mteam", &params(), &site());
        assert_eq!(mv[0].torrent_id, "1202558");
        // 非数字 comment（用户备注）→ 回退老 tid: 标签。
        let mut t2 = dl("b", &["autopt", "tid:42"], "/d", 2000, 2.0);
        t2.comment = "我的备注".into();
        let mv2 = assemble(&[t2], "mteam", &params(), &site());
        assert_eq!(mv2[0].torrent_id, "42");
        // comment 与 tid: 皆无 → 空（与旧接管种行为一致，不退化）。
        let mv3 = assemble(
            &[dl("c", &["autopt"], "/d", 2000, 2.0)],
            "mteam",
            &params(),
            &site(),
        );
        assert_eq!(mv3[0].torrent_id, "");
    }

    #[test]
    fn hnr_not_satisfied_when_short() {
        let list = vec![dl("a", &["autopt"], "/d", 500, 2.0)];
        let mv = assemble(&list, "mteam", &params(), &site());
        assert!(!mv[0].hnr_satisfied);
    }

    #[test]
    fn incomplete_torrent_has_zero_magic_eligibility() {
        let mut t = dl("a", &["autopt"], "/d", 500, 0.2);
        t.progress = 0.5;
        let mv = assemble(&[t], "mteam", &params(), &site());
        assert!(!mv[0].magic_eligible);
    }

    #[test]
    fn protected_flag_detected() {
        let list = vec![dl("a", &["autopt", "autopt:protected"], "/d", 2000, 2.0)];
        let mv = assemble(&list, "mteam", &params(), &site());
        assert!(mv[0].protected);
    }

    #[test]
    fn adopted_official_and_swarm_fallback() {
        // 接管的已有种（无 tid）：官方应从种名后缀识别、做种人数从下载器集群数兜底，
        // 否则官方种漏 S^1.5 加成被低估、易被误删。
        let mut t = dl("a", &["autopt"], "/d", 2000, 2.0);
        t.name = "SONE-434.2024.2160p.DMM.WEB-DL-MTeam".into();
        t.seeders = 12;
        t.leechers = 3;
        let mv = assemble(&[t], "mteam", &params(), &site());
        assert!(mv[0].official, "种名含 -MTeam 应判官方");
        assert_eq!(mv[0].seeders, 12, "做种数应取下载器集群兜底");
        assert_eq!(mv[0].leechers, 3);
        // 非官方种名 → 不误判官方。
        let plain = dl("b", &["autopt"], "/d", 2000, 2.0); // name = "name-b"
        let mv2 = assemble(&[plain], "mteam", &params(), &site());
        assert!(!mv2[0].official);
    }

    #[test]
    fn manual_adoption_targets_untagged() {
        let list = vec![
            dl("a", &["autopt"], "/d", 0, 0.0),
            dl("b", &[], "/d", 0, 0.0),
            dl("c", &["other"], "/d", 0, 0.0),
        ];
        let same_site = ["b".to_string()].into_iter().collect();
        assert_eq!(manual_adoption(&list, &same_site), vec!["b".to_string()]);
    }

    #[test]
    fn nonmanaged_same_site_counts_only_untagged_same_tracker() {
        let mut mteam_untagged = dl("a", &[], "/d", 0, 0.0); // 同站、未托管（用户自有）
        mteam_untagged.tracker = "https://tracker.m-team.cc/announce?x".into();
        let mut mteam_managed = dl("b", &["autopt"], "/d", 0, 0.0); // 同站、已托管 → 不算
        mteam_managed.tracker = "https://tracker.m-team.cc/announce?y".into();
        let mut other_site = dl("c", &[], "/d", 0, 0.0); // 他站 → 不算
        other_site.tracker = "https://tracker.other.org/announce".into();
        let list = vec![mteam_untagged, mteam_managed, other_site];
        let same_site = ["a".to_string(), "b".to_string()].into_iter().collect();
        let (n, sz) = nonmanaged_same_site(&list, &same_site);
        assert_eq!(n, 1);
        assert_eq!(sz, 2 * 1_073_741_824);
    }

    #[test]
    fn assemble_never_includes_untagged_by_tag_scope() {
        // 安全护栏：by_tag 范围下，未打 autopt 标签的种子绝不进入在管视图（故不会被删/计空间）
        let list = vec![
            dl("managed", &["autopt", "autopt:acct:mteam"], "/d", 0, 1.0),
            dl("user-own", &[], "/d", 0, 1.0), // 用户自有、未托管
        ];
        let mv = assemble(&list, "mteam", &params(), &site());
        assert_eq!(mv.len(), 1);
        assert_eq!(mv[0].info_hash, "managed");
    }

    #[test]
    fn assemble_requires_same_site_tracker_index_even_when_tagged() {
        let list = vec![
            dl("managed", &["autopt", "autopt:acct:mteam"], "/d", 0, 1.0),
            dl("other-site", &["autopt", "autopt:acct:mteam"], "/d", 0, 1.0),
        ];
        let mv = assemble(&list, "mteam", &params(), &site());
        assert_eq!(mv.len(), 1);
        assert_eq!(mv[0].info_hash, "managed");
    }
}
