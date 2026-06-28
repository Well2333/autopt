//! 本地观测库（实验性功能）：独立 `data/observations.db`，**仅在开启时打开**。
//!
//! 与主配置/审计彻底分离（config 走 `config.yaml`、audit 走内存）。关闭时为空句柄：
//! 所有写入 noop、计数为 0、连库文件都不创建。开启后无限期保留，供日后离线分析/调 `tuning`。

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
        // 逐种快照：群体(做种/下载人数) + 实测产出。无隐私字段（不含用户名/IP/凭据/种子名）。
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS obs_torrent (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL, account TEXT NOT NULL, tid TEXT NOT NULL,
                size_bytes INTEGER NOT NULL, seeders INTEGER NOT NULL, leechers INTEGER NOT NULL,
                discount TEXT NOT NULL, free_remaining INTEGER NOT NULL, official INTEGER NOT NULL,
                uploaded INTEGER NOT NULL, seeding_secs INTEGER NOT NULL, upspeed INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_obs_torrent_ts ON obs_torrent(ts)")
            .execute(&pool)
            .await?;
        // 账号级快照：反推「魔力」相关变量（魔力账号级、官方不按种归属，只能靠增量分析）。
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS obs_account (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL, account TEXT NOT NULL,
                uploaded INTEGER NOT NULL, downloaded INTEGER NOT NULL,
                bonus REAL NOT NULL, managed INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await?;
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
        upspeed: u64,
    ) -> anyhow::Result<()> {
        let Some(pool) = &self.pool else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO obs_torrent(ts,account,tid,size_bytes,seeders,leechers,discount,\
             free_remaining,official,uploaded,seeding_secs,upspeed) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(ts).bind(account).bind(tid).bind(size_bytes as i64).bind(seeders as i64)
        .bind(leechers as i64).bind(discount).bind(free_remaining).bind(official as i64)
        .bind(uploaded as i64).bind(seeding_secs).bind(upspeed as i64)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// 写入一条账号级观测样本（未开启则 noop）。
    pub async fn insert_obs_account(
        &self, ts: i64, account: &str, uploaded: u64, downloaded: u64, bonus: f64, managed: i64,
    ) -> anyhow::Result<()> {
        let Some(pool) = &self.pool else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO obs_account(ts,account,uploaded,downloaded,bonus,managed) VALUES(?,?,?,?,?,?)",
        )
        .bind(ts).bind(account).bind(uploaded as i64).bind(downloaded as i64).bind(bonus).bind(managed)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// 观测样本累计条数（torrent + account）；未开启返回 0。
    pub async fn count_obs(&self) -> i64 {
        let Some(pool) = &self.pool else {
            return 0;
        };
        let t = sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM obs_torrent")
            .fetch_one(pool).await.map(|(n,)| n).unwrap_or(0);
        let a = sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM obs_account")
            .fetch_one(pool).await.map(|(n,)| n).unwrap_or(0);
        t + a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_is_noop() {
        let s = ObsStore::default();
        assert!(!s.enabled());
        s.insert_obs_account(1, "a", 1, 1, 1.0, 1).await.unwrap(); // noop, no panic
        assert_eq!(s.count_obs().await, 0);
    }

    #[tokio::test]
    async fn enabled_inserts_and_counts() {
        let dir = std::env::temp_dir().join(format!("autopt_obs_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = ObsStore::open_if_enabled(&dir, true).await.unwrap();
        assert!(s.enabled());
        s.insert_obs_torrent(100, "a1", "t9", 20_000, 3, 40, "free", 9000, false, 500, 1234, 800)
            .await.unwrap();
        s.insert_obs_account(100, "a1", 1000, 500, 12.5, 7).await.unwrap();
        assert_eq!(s.count_obs().await, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
