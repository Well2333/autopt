//! 站点接入抽象（spec §3.1/§9）。首期实现 m-team。

pub mod mteam;
pub mod ratelimit;

use async_trait::async_trait;
use autopt_core::magic::MagicModel;
use autopt_core::model::{DownloadSource, TorrentView, UserStats};

/// 搜索查询参数。
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub keyword: Option<String>,
    pub mode: Option<String>,
    pub categories: Vec<String>,
    pub page: u32,
    pub page_size: u32,
    pub sort_field: Option<String>,
    pub sort_dir: Option<String>,
    /// 折扣过滤（如 `FREE` 只返回免费种）；None=不过滤。免费种通常不在「最新/最大」排序里，
    /// 必须用此过滤才能检索到（站点免费种可能多达上千个）。
    pub discount: Option<String>,
    /// 只返回**官方组**种子。具体站点自行翻译（m-team → `teams=[9,44]`）；不支持的站点忽略。
    /// 官方种是魔力核心（独立加成、体积超线性、无 50 槽上限），深挖专属 pass 用。
    pub official_only: bool,
}

/// 站点适配器：把站点专有 API 归一化为统一模型。
#[async_trait]
pub trait SiteAdapter: Send + Sync {
    fn id(&self) -> &str;
    async fn search(&self, q: &SearchQuery) -> anyhow::Result<Vec<TorrentView>>;
    async fn gen_download(&self, torrent_id: &str) -> anyhow::Result<DownloadSource>;
    async fn profile(&self) -> anyhow::Result<Option<UserStats>>;
    /// 该种子在站点的详情页 URL（供 UI 点击跳转）；无法构造则 None。
    fn detail_url(&self, _torrent_id: &str) -> Option<String> {
        None
    }
    /// 该站点的 tracker 主机名（用于识别下载器里「同站但非 autopt 托管」的种子）。
    fn tracker_hosts(&self) -> &'static [&'static str] {
        &[]
    }
    /// 该站点的做种魔力标定（注入给 `autopt_core::scoring`）。默认 = m-team 标定，
    /// 使未提供自定义标定的适配器行为与历史一致；站点可覆写为自己的 `MagicModel`。
    fn magic_model(&self) -> MagicModel {
        MagicModel::default()
    }
    /// 从种子名推断是否该站点的「官方组」种子（接管的已有种无站点数据 tid 时的官方识别兜底）。
    /// 默认无此规则（返回 false）；具体站点按自己的命名规则覆写。
    fn official_from_name(&self, _name: &str) -> bool {
        false
    }
}
