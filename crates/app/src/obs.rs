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
                site_data_known INTEGER NOT NULL DEFAULT 0,
                uploaded INTEGER NOT NULL, seeding_secs INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await?;
        // 无损迁移旧库：历史行保持 0（来源未知）；新样本明确记录站点缓存是否命中。
        let has_site_data_known: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('obs_torrent') WHERE name='site_data_known'",
        )
        .fetch_one(&pool)
        .await?;
        if has_site_data_known == 0 {
            sqlx::query(
                "ALTER TABLE obs_torrent ADD COLUMN site_data_known INTEGER NOT NULL DEFAULT 0",
            )
            .execute(&pool)
            .await?;
        }
        // SQLite 追加可空列，旧数据没有实际下载量，绝不当作零成本。
        for (name, kind) in [
            ("downloader", "TEXT"),
            ("added_on", "INTEGER"),
            ("downloaded", "INTEGER"),
            ("upload_intent", "INTEGER"),
        ] {
            let found: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pragma_table_info('obs_torrent') WHERE name=?",
            )
            .bind(name)
            .fetch_one(&pool)
            .await?;
            if found == 0 {
                sqlx::query(&format!("ALTER TABLE obs_torrent ADD COLUMN {name} {kind}"))
                    .execute(&pool)
                    .await?;
            }
        }
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS obs_transfer_account (
            account TEXT NOT NULL, ts INTEGER NOT NULL, uploaded INTEGER NOT NULL,
            downloaded INTEGER NOT NULL, PRIMARY KEY(account, ts))",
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

    pub async fn upload_history(
        &self,
        account: &str,
        downloader: &str,
        since: i64,
    ) -> anyhow::Result<Vec<(String, i64, i64, i64, i64)>> {
        let Some(pool) = &self.pool else {
            return Ok(vec![]);
        };
        Ok(sqlx::query_as(
            "SELECT tid,added_on,MAX(size_bytes),MAX(uploaded),MAX(downloaded)
            FROM obs_torrent WHERE ts>=? AND added_on>=? AND account=? AND downloader=?
            AND upload_intent=1 AND downloaded IS NOT NULL GROUP BY tid,added_on",
        )
        .bind(since)
        .bind(since)
        .bind(account)
        .bind(downloader)
        .fetch_all(pool)
        .await?)
    }

    pub async fn record_account(
        &self,
        account: &str,
        ts: i64,
        up: u64,
        down: u64,
    ) -> anyhow::Result<()> {
        let Some(pool) = &self.pool else {
            return Ok(());
        };
        sqlx::query("INSERT OR IGNORE INTO obs_transfer_account(account,ts,uploaded,downloaded) VALUES(?,?,?,?)")
            .bind(account).bind(ts).bind(up as i64).bind(down as i64).execute(pool).await?;
        Ok(())
    }

    /// 写入一条逐种观测样本（未开启则 noop）。
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_obs_torrent(
        &self,
        ts: i64,
        account: &str,
        tid: &str,
        size_bytes: u64,
        seeders: u64,
        leechers: u64,
        discount: &str,
        free_remaining: i64,
        official: bool,
        site_data_known: bool,
        uploaded: u64,
        seeding_secs: i64,
        downloader: &str,
        added_on: i64,
        downloaded: u64,
        upload_intent: bool,
    ) -> anyhow::Result<()> {
        let Some(pool) = &self.pool else {
            return Ok(());
        };
        sqlx::query(
            "INSERT INTO obs_torrent(ts,account,tid,size_bytes,seeders,leechers,discount,\
             free_remaining,official,site_data_known,uploaded,seeding_secs,downloader,added_on,downloaded,upload_intent) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(ts)
        .bind(account)
        .bind(tid)
        .bind(size_bytes as i64)
        .bind(seeders as i64)
        .bind(leechers as i64)
        .bind(discount)
        .bind(free_remaining)
        .bind(official as i64)
        .bind(site_data_known as i64)
        .bind(uploaded as i64)
        .bind(seeding_secs)
        .bind(downloader).bind(added_on).bind(downloaded as i64).bind(upload_intent)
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
            .fetch_one(pool)
            .await
            .map(|(n,)| n)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_is_noop() {
        let s = ObsStore::default();
        assert!(!s.enabled());
        s.insert_obs_torrent(
            1, "a", "t", 1, 0, 0, "normal", 0, false, false, 0, 0, "q", 0, 0, false,
        )
        .await
        .unwrap(); // noop, no panic
        assert_eq!(s.count_obs().await, 0);
    }

    #[tokio::test]
    async fn enabled_inserts_and_counts() {
        let dir = std::env::temp_dir().join(format!("autopt_obs_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = ObsStore::open_if_enabled(&dir, true).await.unwrap();
        assert!(s.enabled());
        s.insert_obs_torrent(
            100, "a1", "t9", 20_000, 3, 40, "free", 9000, false, true, 500, 1234, "q", 50, 1000,
            true,
        )
        .await
        .unwrap();
        s.insert_obs_torrent(
            200, "a1", "t9", 20_000, 3, 40, "free", 5400, false, false, 800, 4834, "q", 50, 2000,
            true,
        )
        .await
        .unwrap();
        assert_eq!(s.count_obs().await, 2);
        assert_eq!(
            s.upload_history("a1", "q", 1).await.unwrap(),
            vec![("t9".into(), 50, 20000, 800, 2000)]
        );
        assert!(s.upload_history("a1", "q2", 1).await.unwrap().is_empty());
        assert!(s.upload_history("a1", "q", 51).await.unwrap().is_empty());
        s.record_account("a1", 100, 900, 100).await.unwrap();
        s.record_account("a1", 100, 900, 100).await.unwrap();
        let known: Vec<(i64,)> =
            sqlx::query_as("SELECT site_data_known FROM obs_torrent ORDER BY ts")
                .fetch_all(s.pool.as_ref().unwrap())
                .await
                .unwrap();
        assert_eq!(known, vec![(1,), (0,)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn migrates_existing_database_without_losing_rows() {
        let dir = std::env::temp_dir().join(format!("autopt_obs_migrate_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("observations.db");
        let url = format!("sqlite://{}", db.display());
        let opts = SqliteConnectOptions::from_str(&url)
            .unwrap()
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE obs_torrent (id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, account TEXT NOT NULL, tid TEXT NOT NULL, size_bytes INTEGER NOT NULL, seeders INTEGER NOT NULL, leechers INTEGER NOT NULL, discount TEXT NOT NULL, free_remaining INTEGER NOT NULL, official INTEGER NOT NULL, uploaded INTEGER NOT NULL, seeding_secs INTEGER NOT NULL)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO obs_torrent(ts,account,tid,size_bytes,seeders,leechers,discount,free_remaining,official,uploaded,seeding_secs) VALUES(1,'a','t',1,2,3,'normal',0,0,4,5)")
            .execute(&pool)
            .await
            .unwrap();
        drop(pool);

        let s = ObsStore::open_if_enabled(&dir, true).await.unwrap();
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('obs_torrent') WHERE name='site_data_known'",
        )
        .fetch_one(s.pool.as_ref().unwrap())
        .await
        .unwrap();
        assert_eq!(exists, 1);
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM obs_torrent")
            .fetch_one(s.pool.as_ref().unwrap())
            .await
            .unwrap();
        assert_eq!(rows, 1);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
