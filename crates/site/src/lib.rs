//! 站点接入抽象（spec §3.1/§9）。首期实现 m-team。

pub mod mteam;
pub mod ratelimit;

use async_trait::async_trait;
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
}
