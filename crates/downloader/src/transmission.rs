//! Transmission RPC 客户端。标签用 `labels` 承载（spec §8/§11）。

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::{AddOpts, DlTorrent, Downloader, Source};

const SESSION_HEADER: &str = "X-Transmission-Session-Id";

pub struct TransmissionClient {
    client: reqwest::Client,
    endpoint: String,
    name: String,
    username: Option<String>,
    password: Option<String>,
    session_id: Mutex<String>,
}

impl TransmissionClient {
    pub async fn connect(
        name: &str,
        base: &str,
        username: Option<&str>,
        password: Option<&str>,
        proxy: Option<&str>,
    ) -> anyhow::Result<Self> {
        let base = base.trim_end_matches('/');
        let endpoint = if base.ends_with("/rpc") {
            base.to_string()
        } else {
            format!("{base}/transmission/rpc")
        };
        let mut builder = reqwest::Client::builder()
            .user_agent("autopt/0.1")
            .timeout(std::time::Duration::from_secs(30));
        if let Some(p) = proxy.filter(|s| !s.is_empty()) {
            match reqwest::Proxy::all(p) {
                Ok(px) => builder = builder.proxy(px),
                Err(e) => tracing::warn!("Transmission 代理无效 {p}: {e}"),
            }
        }
        let client = builder.build()?;
        let me = TransmissionClient {
            client,
            endpoint,
            name: name.to_string(),
            username: username.map(String::from),
            password: password.map(String::from),
            session_id: Mutex::new(String::new()),
        };
        // 触发一次握手以获取 session id。
        me.rpc("session-get", json!({})).await?;
        Ok(me)
    }

    /// 执行一次 RPC，自动处理 409 + session-id 握手。
    async fn rpc(&self, method: &str, arguments: Value) -> anyhow::Result<Value> {
        let body = json!({ "method": method, "arguments": arguments });
        for _ in 0..2 {
            let sid = self.session_id.lock().await.clone();
            let mut req = self
                .client
                .post(&self.endpoint)
                .header(SESSION_HEADER, sid)
                .json(&body);
            if let Some(u) = &self.username {
                req = req.basic_auth(u, self.password.clone());
            }
            let resp = req.send().await?;
            if resp.status().as_u16() == 409 {
                if let Some(new_sid) = resp.headers().get(SESSION_HEADER).and_then(|v| v.to_str().ok())
                {
                    *self.session_id.lock().await = new_sid.to_string();
                    continue;
                }
            }
            let resp = resp.error_for_status()?;
            let v: Value = resp.json().await?;
            if v.get("result").and_then(|r| r.as_str()) != Some("success") {
                anyhow::bail!("Transmission RPC 失败: {v}");
            }
            return Ok(v.get("arguments").cloned().unwrap_or(Value::Null));
        }
        anyhow::bail!("Transmission RPC 握手失败")
    }
}

/// 状态码 → 字符串。
fn state_str(status: i64) -> &'static str {
    match status {
        0 => "stopped",
        1 | 2 => "checking",
        3 | 4 => "downloading",
        5 | 6 => "seeding",
        _ => "unknown",
    }
}

/// 映射 torrent-get 的一条记录为 DlTorrent。
pub fn map_torrent(t: &Value) -> DlTorrent {
    let labels = t
        .get("labels")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let status = t.get("status").and_then(|v| v.as_i64()).unwrap_or(-1);
    DlTorrent {
        hash: t.get("hashString").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        name: t.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        size: t.get("totalSize").and_then(|v| v.as_u64()).unwrap_or(0),
        save_path: t.get("downloadDir").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        state: state_str(status).to_string(),
        uploaded: t.get("uploadedEver").and_then(|v| v.as_u64()).unwrap_or(0),
        ratio: t.get("uploadRatio").and_then(|v| v.as_f64()).unwrap_or(0.0),
        upspeed: t.get("rateUpload").and_then(|v| v.as_u64()).unwrap_or(0),
        seeding_time: t.get("secondsSeeding").and_then(|v| v.as_i64()).unwrap_or(0),
        tags: labels,
        category: String::new(),
        progress: t.get("percentDone").and_then(|v| v.as_f64()).unwrap_or(0.0),
        // trackers: [{announce, ...}]；取首个 announce 作为主 tracker。
        tracker: t
            .get("trackers")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|tr| tr.get("announce"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
    }
}

#[async_trait]
impl Downloader for TransmissionClient {
    fn id(&self) -> &str {
        &self.name
    }

    async fn list(&self) -> anyhow::Result<Vec<DlTorrent>> {
        let fields = json!({
            "fields": ["hashString","name","totalSize","downloadDir","status",
                "uploadedEver","uploadRatio","rateUpload","secondsSeeding","labels","percentDone","trackers"]
        });
        let args = self.rpc("torrent-get", fields).await?;
        let list = args.get("torrents").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        Ok(list.iter().map(map_torrent).collect())
    }

    async fn add(&self, src: Source, opts: &AddOpts) -> anyhow::Result<Option<String>> {
        let mut args = json!({ "paused": opts.paused });
        match src {
            Source::Url(u) => args["filename"] = json!(u),
            Source::Bytes(b) => {
                use base64_lite::encode;
                args["metainfo"] = json!(encode(&b));
            }
        }
        if let Some(sp) = &opts.save_path {
            args["download-dir"] = json!(sp);
        }
        if !opts.tags.is_empty() {
            args["labels"] = json!(opts.tags);
        }
        let res = self.rpc("torrent-add", args).await?;
        let hash = res
            .pointer("/torrent-added/hashString")
            .or_else(|| res.pointer("/torrent-duplicate/hashString"))
            .and_then(|v| v.as_str())
            .map(String::from);
        Ok(hash)
    }

    async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
        if hashes.is_empty() || tags.is_empty() {
            return Ok(());
        }
        // Transmission set 会替换 labels，故先取并集。
        let current = self.list().await?;
        for h in hashes {
            let mut set: Vec<String> = current
                .iter()
                .find(|t| &t.hash == h)
                .map(|t| t.tags.clone())
                .unwrap_or_default();
            for tag in tags {
                if !set.contains(tag) {
                    set.push(tag.clone());
                }
            }
            self.rpc("torrent-set", json!({ "ids": [h], "labels": set })).await?;
        }
        Ok(())
    }

    async fn remove_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
        if hashes.is_empty() || tags.is_empty() {
            return Ok(());
        }
        let current = self.list().await?;
        for h in hashes {
            if let Some(t) = current.iter().find(|t| &t.hash == h) {
                let set: Vec<String> =
                    t.tags.iter().filter(|x| !tags.contains(x)).cloned().collect();
                self.rpc("torrent-set", json!({ "ids": [h], "labels": set })).await?;
            }
        }
        Ok(())
    }

    async fn delete(&self, hash: &str, delete_files: bool) -> anyhow::Result<()> {
        self.rpc(
            "torrent-remove",
            json!({ "ids": [hash], "delete-local-data": delete_files }),
        )
        .await?;
        Ok(())
    }

    async fn free_space(&self, path: Option<&str>) -> anyhow::Result<Option<u64>> {
        let p = path.unwrap_or("/");
        let args = self.rpc("free-space", json!({ "path": p })).await?;
        Ok(args.get("size-bytes").and_then(|v| v.as_u64()))
    }
}

/// 极简 base64 编码（避免额外依赖）。
mod base64_lite {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((n >> 6) & 63) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(n & 63) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    #[cfg(test)]
    mod t {
        use super::*;
        #[test]
        fn known_vectors() {
            assert_eq!(encode(b""), "");
            assert_eq!(encode(b"f"), "Zg==");
            assert_eq!(encode(b"fo"), "Zm8=");
            assert_eq!(encode(b"foo"), "Zm9v");
            assert_eq!(encode(b"foobar"), "Zm9vYmFy");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn map_torrent_fields_and_state() {
        let t = json!({
            "hashString": "deadbeef",
            "name": "Y",
            "totalSize": 2048u64,
            "downloadDir": "/data",
            "status": 6,
            "uploadedEver": 1024u64,
            "uploadRatio": 0.5,
            "rateUpload": 100u64,
            "secondsSeeding": 7200,
            "labels": ["autopt", "tid:7"],
            "percentDone": 1.0
        });
        let d = map_torrent(&t);
        assert_eq!(d.hash, "deadbeef");
        assert_eq!(d.state, "seeding");
        assert_eq!(d.size, 2048);
        assert_eq!(d.seeding_time, 7200);
        assert_eq!(d.tags, vec!["autopt", "tid:7"]);
    }

    #[test]
    fn state_mapping() {
        assert_eq!(state_str(0), "stopped");
        assert_eq!(state_str(4), "downloading");
        assert_eq!(state_str(6), "seeding");
    }
}
