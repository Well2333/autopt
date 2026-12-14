//! 下载器抽象（spec §3.2/§11）。当前唯一受支持后端为 qBittorrent。
//! trait 及其 default no-op 方法保留为「可选能力的优雅降级契约」(§9),便于未来接入新后端与测试 mock;
//! Transmission 实现已移除(RPC 无 per-file 可用性/force-start/share-limits,能力缺口过大)。

pub mod qbittorrent;

use async_trait::async_trait;

/// 只保留 tracker 故障类别，不向上层传递含 passkey 的 URL 或原始错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerStatus {
    Working,
    DnsError,
    NetworkError,
    Unknown,
}

impl TrackerStatus {
    pub fn unreachable(self) -> bool {
        matches!(self, Self::DnsError | Self::NetworkError)
    }
}

/// 下载器权威队列设置。None 表示无限；Some(0) 表示该方向禁止活动。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QueueSettings {
    pub enabled: bool,
    pub max_downloads: Option<usize>,
    pub max_uploads: Option<usize>,
    pub max_active: Option<usize>,
    pub ignore_slow: bool,
    /// 全局及每种连接上限，None=未提供或未限量；关闭队列时仍有效。
    pub max_connections: Option<usize>,
    pub max_connections_per_torrent: Option<usize>,
}

/// 加种来源（与 core::DownloadSource 等价，避免下载器 crate 依赖 core）。
#[derive(Debug, Clone)]
pub enum Source {
    Url(String),
    Bytes(Vec<u8>),
}

/// 下载器中一个种子的实时快照。
#[derive(Debug, Clone, Default)]
pub struct DlTorrent {
    pub hash: String,
    pub name: String,
    pub size: u64,
    pub save_path: String,
    pub state: String,
    pub uploaded: u64,
    pub ratio: f64,
    pub upspeed: u64,
    /// 已做种秒数。
    pub seeding_time: i64,
    /// 下载完成时刻（unix 秒）；<=0=未知。不能用活跃做种计时替代完成后的墙钟年龄。
    pub completed_at: i64,
    pub tags: Vec<String>,
    pub category: String,
    /// 完成进度 0.0~1.0。
    pub progress: f64,
    /// 主 tracker URL（用于识别种子所属站点）；可能为空。
    pub tracker: String,
    /// 种子文件的 `comment` 字段（m-team 等站点把站点 tid 写在此处；下载器列表接口原样返回，零额外请求）。
    /// 用于派生 `torrent_id`（见 `tags::resolve_tid`），取代原先专门存 tid 的 `tid:` 标签。可能为空。
    pub comment: String,
    /// 集群做种数（tracker 汇报）；用于接管种无站点数据时估算魔力稀缺度。0=未知。
    pub seeders: u64,
    /// 集群下载数（tracker 汇报）。0=未知。
    pub leechers: u64,
    /// 加种时刻（unix 秒）。0=未知。仅作日志/兜底,死种计时用 time_active。
    pub added_on: i64,
    /// 当前瞬时下载速率（B/s）。0=零速。死种检测的「正在推进」豁免与滞涨判据。
    pub dlspeed: u64,
    /// 活跃下载秒数（排除暂停/限速时段）：qBit time_active / tr secondsDownloading。0=未知。
    /// 死种检测主时钟——下载器侧持久值、重启安全。
    pub time_active: i64,
    /// 已下载字节（精确判「零下载」，优于 size×progress 浮点反推）。
    pub downloaded: u64,
    /// 仅迁移旧版保护限速时使用。
    pub download_limit: Option<i64>,
    /// 完整度：连接到的 swarm 能拼出的完整副本比例（qBit availability）。<1.0=拼不出完整副本；<0=无读数。
    pub availability: f64,
    /// 最后见到完整副本的时刻（unix 秒，qBit seen_complete）。<=0=从未见过/无读数。
    pub seen_complete: i64,
    /// 最近一次有上传/下载活动的时刻（unix 秒，qBit last_activity）。<=0=未知。
    /// 与瞬时速率互补，用于识别“当前零速但刚有传输”与“长期完全冷却”。
    pub last_activity: i64,
}

impl DlTorrent {
    /// 未完成字节（在途占用）。
    pub fn remaining_bytes(&self) -> u64 {
        let done = (self.size as f64 * self.progress).round() as u64;
        self.size.saturating_sub(done)
    }
}

/// 加种选项。
#[derive(Debug, Clone, Default)]
pub struct AddOpts {
    pub save_path: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub paused: bool,
    /// 已校验种子文件的预期 hash；提供时必须确认进入下载器，才算加种成功。
    pub expected_hashes: Vec<String>,
}

/// 下载器全局速率与限速快照（字节/秒）。`*_limit` 为 None 表示该方向未设全局限速。
#[derive(Debug, Clone, Default)]
pub struct SpeedInfo {
    /// 当前全局上传速率（B/s）。
    pub up_speed: u64,
    /// 当前全局下载速率（B/s）。
    pub dl_speed: u64,
    /// 全局上传限速（B/s）；None=未限速。
    pub up_limit: Option<u64>,
    /// 全局下载限速（B/s）；None=未限速。
    pub dl_limit: Option<u64>,
}

impl SpeedInfo {
    /// 上传链路是否已饱和（当前上传速率达限速的 `frac` 以上）。无已知限速则视为未饱和。
    pub fn upload_saturated(&self, frac: f64) -> bool {
        match self.up_limit {
            Some(lim) if lim > 0 => self.up_speed as f64 >= lim as f64 * frac,
            _ => false,
        }
    }
}

#[async_trait]
pub trait Downloader: Send + Sync {
    fn id(&self) -> &str;
    /// 列出全部种子（管理范围过滤由上层用 core::scope 处理）。
    async fn list(&self) -> anyhow::Result<Vec<DlTorrent>>;
    /// 仅列出"正在下载"的种子（轻量，用于高频 T1 刷新）。默认=从全量过滤未完成的。
    async fn list_downloading(&self) -> anyhow::Result<Vec<DlTorrent>> {
        Ok(self.list().await?.into_iter().filter(|t| t.progress < 1.0).collect())
    }
    /// 加种；返回 info_hash（若下载器提供）。
    async fn add(&self, src: Source, opts: &AddOpts) -> anyhow::Result<Option<String>>;
    /// 给已有种子补打标签（用于接管现有种子）。
    async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()>;
    /// 移除标签（用于取消保护等）。
    async fn remove_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()>;
    /// 列出下载器**全局标签定义**（qBit 维护全局标签表，removeTags 后标签定义仍残留）。
    /// 不支持全局标签的下载器（如 Transmission 用每种子 label）返回空，调用方据此跳过清理。
    async fn list_tags(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }
    /// 删除**全局标签定义**（清理用过即弃的孤儿标签，如 `free_until:*`）。默认 no-op。
    async fn delete_tags(&self, _tags: &[String]) -> anyhow::Result<()> {
        Ok(())
    }
    /// 该种子是否被 tracker 判为「未注册/已移除」（站点主动删种后 tracker 汇报 unregistered）。
    /// 用于自动清理被站点移除的死种。默认 `Ok(false)`（不支持查询的下载器视为未移除，保守不删）。
    async fn is_unregistered(&self, _hash: &str) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// 查询指定站点真实 tracker 的连通性；None=后端不支持。无连接/零速本身不是网络故障证据。
    async fn tracker_status(&self, _hash: &str, _hosts: &[&str]) -> anyhow::Result<Option<TrackerStatus>> {
        Ok(None)
    }
    /// 删除种子；`delete_files` 同时移除源文件。
    async fn delete(&self, hash: &str, delete_files: bool) -> anyhow::Result<()>;
    /// 可用空间（字节）；None 表示该下载器不支持上报。
    async fn free_space(&self, path: Option<&str>) -> anyhow::Result<Option<u64>>;
    /// 读取全局速率与限速；默认 None（未实现/不支持）。
    async fn speed_info(&self) -> anyhow::Result<Option<SpeedInfo>> {
        Ok(None)
    }
    /// 该下载器**同时可做种/活动的种子数上限**（如 qBit 队列上限 max_active_*）；None=不限/不支持。
    /// autopt 默认按字节(capacity_cap)管理，但若下载器的种子数上限比字节 cap 更紧，会把它当作额外的
    /// 「接近装满」信号——上传盒据此冷种换热种，避免种子加进去只排队不做种（既不上传也不产魔力）。默认 None。
    async fn active_torrent_limit(&self) -> anyhow::Result<Option<usize>> {
        Ok(None)
    }
    /// 完整队列能力；不支持时不启用自动槽位调度。
    async fn queue_settings(&self) -> anyhow::Result<Option<QueueSettings>> {
        Ok(None)
    }
    /// 暂停/恢复指定种子（不删除、不改分享限制）。
    async fn set_paused(&self, _hashes: &[String], _paused: bool) -> anyhow::Result<()> {
        anyhow::bail!("下载器不支持队列暂停/恢复")
    }
    /// 设置某个种子的下载限速（字节/秒）。用于「停止下载但保留上传」：传一个接近 0 的值
    /// 即可基本停掉下载、同时该种子继续做种上传已有分块。默认 no-op。
    async fn set_download_limit(&self, _hash: &str, _bytes_per_sec: i64) -> anyhow::Result<()> {
        Ok(())
    }
    /// 强制开始/取消强制（绕过做种队列限制）。`value=true` 进入 forced 状态、不被队列暂停。
    /// 用于「魔力保活」高魔力低上传种。默认 no-op（不支持的下载器忽略）。
    async fn set_force_start(&self, _hashes: &[String], _value: bool) -> anyhow::Result<()> {
        Ok(())
    }
    /// 设置某个种子的上传限速（字节/秒，0=不限）。用于压低强制做种种的单种资源占用。默认 no-op。
    async fn set_upload_limit(&self, _hash: &str, _bytes_per_sec: i64) -> anyhow::Result<()> {
        Ok(())
    }
    /// 设置一组种子的分享限制（ratio / 做种时长 / 闲置做种时长，单位秒；-1=无限、-2=用全局）。
    /// 用于让强制做种种不被分享限制自动停种。默认 no-op。
    async fn set_share_limits(&self, _hashes: &[String], _ratio: f64, _seeding_secs: i64, _inactive_secs: i64) -> anyhow::Result<()> {
        Ok(())
    }
    /// 列出某种子的**每文件**状态（用于按可用性优化下载）。默认 `Ok(vec![])`——
    /// 不支持文件级操作的下载器返回空,上层据此跳过文件优化(§9 可选注入降级)。
    async fn files(&self, _hash: &str) -> anyhow::Result<Vec<FileEntry>> {
        Ok(vec![])
    }
    /// 批量设置某种子内一组文件的下载优先级(同一 priority 值:0=不下/1=普通/6=高/7=最高)。默认 no-op。
    async fn set_file_priorities(&self, _hash: &str, _indices: &[u32], _priority: u32) -> anyhow::Result<()> {
        Ok(())
    }
}

/// 某种子内单个文件的状态(取自下载器文件接口)。
#[derive(Debug, Clone, Default)]
pub struct FileEntry {
    pub index: u32,
    pub name: String,
    pub size: u64,
    /// 完成比 0~1。
    pub progress: f64,
    /// 当前优先级(0/1/6/7)。
    pub priority: u32,
    /// 可用性(该文件在 swarm 可拼出的完整副本数;<1=还没人下完;<0=无读数)。
    pub availability: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_bytes_from_progress() {
        let t = DlTorrent {
            size: 1000,
            progress: 0.25,
            ..Default::default()
        };
        assert_eq!(t.remaining_bytes(), 750);
        let done = DlTorrent {
            size: 1000,
            progress: 1.0,
            ..Default::default()
        };
        assert_eq!(done.remaining_bytes(), 0);
    }
}
