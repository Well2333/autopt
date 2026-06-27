//! qBittorrent Web API v2 客户端。

use async_trait::async_trait;
use serde_json::Value;

use crate::{AddOpts, DlTorrent, Downloader, SpeedInfo, Source};

pub struct QbitClient {
    client: reqwest::Client,
    base: String,
    name: String,
}

impl QbitClient {
    /// 连接并登录，返回已持有 SID cookie 的客户端。
    pub async fn connect(
        name: &str,
        base: &str,
        username: &str,
        password: &str,
        proxy: Option<&str>,
    ) -> anyhow::Result<Self> {
        let base = base.trim_end_matches('/').to_string();
        let mut builder = reqwest::Client::builder()
            .cookie_store(true)
            .danger_accept_invalid_certs(false)
            .user_agent("autopt/0.1")
            .timeout(std::time::Duration::from_secs(30));
        if let Some(p) = proxy.filter(|s| !s.is_empty()) {
            match reqwest::Proxy::all(p) {
                Ok(px) => builder = builder.proxy(px),
                Err(e) => tracing::warn!("qBittorrent 代理无效 {p}: {e}"),
            }
        }
        let client = builder.build()?;
        let me = QbitClient {
            client,
            base,
            name: name.to_string(),
        };
        me.login(username, password).await?;
        Ok(me)
    }

    async fn login(&self, username: &str, password: &str) -> anyhow::Result<()> {
        let url = format!("{}/api/v2/auth/login", self.base);
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("username", username), ("password", password)])
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !login_ok(status.is_success(), &body) {
            anyhow::bail!("qBittorrent 登录失败 (status={status}, body={body})");
        }
        Ok(())
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v2{}", self.base, path)
    }
}

/// 判定 qBittorrent 登录是否成功（纯逻辑）。
/// 旧版：200 + "Ok."；新版：204 No Content（空体）；凭据错误：200 + "Fails."。
fn login_ok(status_success: bool, body: &str) -> bool {
    status_success && !body.trim().eq_ignore_ascii_case("Fails.")
}

#[cfg(test)]
mod login_tests {
    use super::login_ok;

    #[test]
    fn accepts_ok_and_204_empty() {
        assert!(login_ok(true, "Ok.")); // 旧版 200 Ok.
        assert!(login_ok(true, "")); // 新版 204 空体
        assert!(login_ok(true, "  ")); // 空白体
    }

    #[test]
    fn rejects_fails_and_non_2xx() {
        assert!(!login_ok(true, "Fails.")); // 凭据错误
        assert!(!login_ok(true, "fails.")); // 大小写不敏感
        assert!(!login_ok(false, "")); // 403 被封等
    }
}

/// 把 `/torrents/info` 的一条 JSON 映射为 DlTorrent。
pub fn map_torrent(t: &Value) -> DlTorrent {
    let tags = t
        .get("tags")
        .and_then(|v| v.as_str())
        .map(|s| {
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    DlTorrent {
        hash: t.get("hash").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        name: t.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        size: t.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
        save_path: t
            .get("save_path")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        state: t.get("state").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        uploaded: t.get("uploaded").and_then(|v| v.as_u64()).unwrap_or(0),
        ratio: t.get("ratio").and_then(|v| v.as_f64()).unwrap_or(0.0),
        upspeed: t.get("upspeed").and_then(|v| v.as_u64()).unwrap_or(0),
        seeding_time: t.get("seeding_time").and_then(|v| v.as_i64()).unwrap_or(0),
        tags,
        category: t.get("category").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        progress: t.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0),
        tracker: t.get("tracker").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
    }
}

#[async_trait]
impl Downloader for QbitClient {
    fn id(&self) -> &str {
        &self.name
    }

    async fn list(&self) -> anyhow::Result<Vec<DlTorrent>> {
        let url = self.url("/torrents/info");
        let arr: Vec<Value> = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(arr.iter().map(map_torrent).collect())
    }

    async fn list_downloading(&self) -> anyhow::Result<Vec<DlTorrent>> {
        // qBit 支持 filter=downloading，只返回下载中的种子（轻量，T1 用）。
        let url = self.url("/torrents/info?filter=downloading");
        let arr: Vec<Value> = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(arr.iter().map(map_torrent).collect())
    }

    async fn add(&self, src: Source, opts: &AddOpts) -> anyhow::Result<Option<String>> {
        let url = self.url("/torrents/add");
        let mut form = reqwest::multipart::Form::new();
        match src {
            Source::Url(u) => form = form.text("urls", u),
            Source::Bytes(b) => {
                let part = reqwest::multipart::Part::bytes(b)
                    .file_name("a.torrent")
                    .mime_str("application/x-bittorrent")?;
                form = form.part("torrents", part);
            }
        }
        if let Some(sp) = &opts.save_path {
            form = form.text("savepath", sp.clone());
        }
        if let Some(c) = &opts.category {
            form = form.text("category", c.clone());
        }
        if !opts.tags.is_empty() {
            form = form.text("tags", opts.tags.join(","));
        }
        form = form.text("paused", if opts.paused { "true" } else { "false" });
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .multipart(form)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            anyhow::bail!("qBittorrent 加种失败 (status={status}, body={body})");
        }
        // qBit add 不返回 hash；依赖标签去重/纳管。
        Ok(None)
    }

    async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
        if hashes.is_empty() || tags.is_empty() {
            return Ok(());
        }
        let url = self.url("/torrents/addTags");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hashes.join("|")), ("tags", tags.join(","))])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn remove_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
        if hashes.is_empty() || tags.is_empty() {
            return Ok(());
        }
        let url = self.url("/torrents/removeTags");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hashes.join("|")), ("tags", tags.join(","))])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn delete(&self, hash: &str, delete_files: bool) -> anyhow::Result<()> {
        let url = self.url("/torrents/delete");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[
                ("hashes", hash.to_string()),
                ("deleteFiles", delete_files.to_string()),
            ])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn free_space(&self, _path: Option<&str>) -> anyhow::Result<Option<u64>> {
        let url = self.url("/sync/maindata");
        let v: Value = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let free = v
            .pointer("/server_state/free_space_on_disk")
            .and_then(|x| x.as_u64());
        Ok(free)
    }

    async fn set_download_limit(&self, hash: &str, bytes_per_sec: i64) -> anyhow::Result<()> {
        // qBit：limit 单位 B/s，0=不限速。停下载传 1（≈0），种子仍继续上传。
        let limit = bytes_per_sec.max(1);
        let url = self.url("/torrents/setDownloadLimit");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hash.to_string()), ("limit", limit.to_string())])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn speed_info(&self) -> anyhow::Result<Option<SpeedInfo>> {
        // /transfer/info 同时给出当前全局速率与生效的全局限速（含 alt 模式），单位 B/s。
        let url = self.url("/transfer/info");
        let v: Value = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(Some(parse_transfer_info(&v)))
    }
}

/// 解析 qBit `/transfer/info`：限速为 0 视为「未限速」(None)。
pub fn parse_transfer_info(v: &Value) -> SpeedInfo {
    let nz = |key: &str| v.get(key).and_then(|x| x.as_u64()).filter(|&n| n > 0);
    SpeedInfo {
        up_speed: v.get("up_info_speed").and_then(|x| x.as_u64()).unwrap_or(0),
        dl_speed: v.get("dl_info_speed").and_then(|x| x.as_u64()).unwrap_or(0),
        up_limit: nz("up_rate_limit"),
        dl_limit: nz("dl_rate_limit"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn map_torrent_parses_tags_and_fields() {
        let t = json!({
            "hash": "abc123",
            "name": "X",
            "size": 1000u64,
            "save_path": "/downloads",
            "state": "uploading",
            "uploaded": 500u64,
            "ratio": 1.5,
            "upspeed": 2048u64,
            "seeding_time": 3600,
            "tags": "autopt, autopt:mteam, tid:42",
            "category": "movies",
            "progress": 1.0
        });
        let d = map_torrent(&t);
        assert_eq!(d.hash, "abc123");
        assert_eq!(d.size, 1000);
        assert_eq!(d.tags, vec!["autopt", "autopt:mteam", "tid:42"]);
        assert_eq!(d.seeding_time, 3600);
        assert!((d.ratio - 1.5).abs() < 1e-9);
    }

    #[test]
    fn map_torrent_empty_tags() {
        let d = map_torrent(&json!({"hash":"h","tags":""}));
        assert!(d.tags.is_empty());
    }

    #[test]
    fn transfer_info_maps_speeds_and_limits() {
        let s = parse_transfer_info(&json!({
            "up_info_speed": 1048576u64, "dl_info_speed": 2097152u64,
            "up_rate_limit": 5242880u64, "dl_rate_limit": 0u64
        }));
        assert_eq!(s.up_speed, 1048576);
        assert_eq!(s.dl_speed, 2097152);
        assert_eq!(s.up_limit, Some(5242880));
        assert_eq!(s.dl_limit, None); // 0 → 未限速
    }
}
