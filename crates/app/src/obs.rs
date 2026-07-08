//! 本地观测库（实验性功能）：独立 `data/observations.db`，**仅在开启时打开**。
//!
//! 与主配置/审计彻底分离（config 走 `config.yaml`、audit 走内存）。关闭时为空句柄：
//! 所有写入 noop、计数为 0、连库文件都不创建。开启后无限期保留，供日后离线分析/调 `tuning`。
//!
//! 范围（2026-06-30 收敛）：**只采逐种「上传需求」快照**。账号级魔力快照已移除——
//! 它要回答的「魔力是否随时间线性累积、淘汰低值种是否伤魔力」已用首批数据验证为真
//! （见 `docs/guidelines/observation.md`），无需再让所有人重复采集，也省掉每小时一次的站点 profile 调用。
//! 仍未验证、值得继续积累的是「哪些种子特征(体积/人数/free/官方)预测真实上传字节产出」——由 obs_torrent 承担。

use anyhow::Context;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::Path;
use std::str::FromStr;

/// 观测库句柄；`None` = 未开启。
#[derive(Clone, Default)]
pub struct ObsStore {
    pool: Option<SqlitePool>,
}

impl ObsStore {
    /// 仅当 `enabled` 时建/连 `observations.db`；否则返回空句柄（不创建文件）。
    pub async fn open_if_enabled(data_dir: &Path, enabled: bool) -> anyhow::Result<Self> {
        if !enabled {
            return Ok(ObsStore::default());
        }
        let db = data_dir.join("observations.db");
        let url = format!("sqlite://{}", db.display());
        let opts = SqliteConnectOptions::from_str(&url)
            .context("解析观测库路径")?
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(opts)
            .await
            .context("连接观测库")?;
        // 逐种快照：特征(体积/群体/free/官方) + 实测上传字节产出。无隐私字段（不含用户名/IP/凭据/种子名）。
        // 目的：离线回归「哪些特征预测真实上传需求」。不记瞬时上行(upspeed)——单点噪声大，
        // 真实吞吐看相邻快照的 uploaded 增量即可。
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS obs_torrent (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL, account TEXT NOT NULL, tid TEXT NOT NULL,
                size_bytes INTEGER NOT NULL, seeders INTEGER NOT NULL, leechers INTEGER NOT NULL,
                discount TEXT NOT NULL, free_remaining INTEGER NOT NULL, official INTEGER NOT NULL,
                uploaded INTEGER NOT NULL, seeding_secs INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_obs_torrent_ts ON obs_torrent(ts)")
            .execute(&pool)
            .await?;
        // 账号级魔力快照已移除：其假设(魔力随时间线性累积、淘汰低值种不伤魔力)已被首批数据验证为真，
        // 不再重复采集（也省掉每小时一次 site.profile() 调用）。详见 docs/guidelines/observation.md。
        Ok(ObsStore { pool: Some(pool) })
    }

    /// 是否已开启（连库）。
    pub fn enabled(&self) -> bool {
        self.pool.is_some()
    }

    /// 写入一条逐种观测样本（未开启则 noop）。
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_obs_torrent(
        &self, ts: i64, account: &str, tid: &str, size_bytes: u64, seeders: u64, leechers: u64,
        discount: &str, free_remaining: i64, official: bool, uploaded: u64, seeding_secs: i64,
    ) -> anyhow::Result<()> {
        let Some(pool) = &self.pool else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO obs_torrent(ts,account,tid,size_bytes,seeders,leechers,discount,\
             free_remaining,official,uploaded,seeding_secs) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(ts).bind(account).bind(tid).bind(size_bytes as i64).bind(seeders as i64)
        .bind(leechers as i64).bind(discount).bind(free_remaining).bind(official as i64)
        .bind(uploaded as i64).bind(seeding_secs)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// 观测样本累计条数（逐种）；未开启返回 0。
    pub async fn count_obs(&self) -> i64 {
        let Some(pool) = &self.pool else {
            return 0;
        };
        sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM obs_torrent")
            .fetch_one(pool).await.map(|(n,)| n).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_is_noop() {
        let s = ObsStore::default();
        assert!(!s.enabled());
        s.insert_obs_torrent(1, "a", "t", 1, 0, 0, "normal", 0, false, 0, 0).await.unwrap(); // noop, no panic
        assert_eq!(s.count_obs().await, 0);
    }

    #[tokio::test]
    async fn enabled_inserts_and_counts() {
        let dir = std::env::temp_dir().join(format!("autopt_obs_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = ObsStore::open_if_enabled(&dir, true).await.unwrap();
        assert!(s.enabled());
        s.insert_obs_torrent(100, "a1", "t9", 20_000, 3, 40, "free", 9000, false, 500, 1234)
            .await.unwrap();
        s.insert_obs_torrent(200, "a1", "t9", 20_000, 3, 40, "free", 5400, false, 800, 4834)
            .await.unwrap();
        assert_eq!(s.count_obs().await, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
