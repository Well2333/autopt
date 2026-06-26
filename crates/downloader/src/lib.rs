//! 下载器抽象（spec §3.2/§11）。实现 qBittorrent 与 Transmission。

pub mod qbittorrent;
pub mod transmission;

use async_trait::async_trait;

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
    pub tags: Vec<String>,
    pub category: String,
    /// 完成进度 0.0~1.0。
    pub progress: f64,
    /// 主 tracker URL（用于识别种子所属站点）；可能为空。
    pub tracker: String,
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
}

#[async_trait]
pub trait Downloader: Send + Sync {
    fn id(&self) -> &str;
    /// 列出全部种子（管理范围过滤由上层用 core::scope 处理）。
    async fn list(&self) -> anyhow::Result<Vec<DlTorrent>>;
    /// 加种；返回 info_hash（若下载器提供）。
    async fn add(&self, src: Source, opts: &AddOpts) -> anyhow::Result<Option<String>>;
    /// 给已有种子补打标签（用于接管现有种子）。
    async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()>;
    /// 移除标签（用于取消保护等）。
    async fn remove_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()>;
    /// 删除种子；`delete_files` 同时移除源文件。
    async fn delete(&self, hash: &str, delete_files: bool) -> anyhow::Result<()>;
    /// 可用空间（字节）；None 表示该下载器不支持上报。
    async fn free_space(&self, path: Option<&str>) -> anyhow::Result<Option<u64>>;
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
