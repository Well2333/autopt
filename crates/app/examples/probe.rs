//! 只读联调探针：验证真实 qBittorrent 连接与 m-team 搜索。
//! 凭据从环境变量读取（绝不硬编码）。绝不写入/删除任何数据。
//!
//! 运行：
//!   QBIT_URL=.. QBIT_USER=.. QBIT_PASS=.. MTEAM_API_KEY=.. \
//!     cargo run -p autopt --example probe

use autopt_core::model::tags;
use autopt_downloader::{qbittorrent::QbitClient, Downloader};
use autopt_site::{mteam::MTeamAdapter, SearchQuery, SiteAdapter};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if let (Ok(url), Ok(user), Ok(pass)) = (
        std::env::var("QBIT_URL"),
        std::env::var("QBIT_USER"),
        std::env::var("QBIT_PASS"),
    ) {
        println!("== qBittorrent: 连接 {url} ==");
        let qb = QbitClient::connect("test", &url, &user, &pass, None).await?;
        let list = qb.list().await?;
        let managed = list
            .iter()
            .filter(|t| t.tags.iter().any(|x| x == tags::ROOT))
            .count();
        let total_size: u64 = list.iter().map(|t| t.size).sum();
        println!(
            "  种子总数: {}  带 autopt 标签: {}  合计大小: {:.2} GiB",
            list.len(),
            managed,
            total_size as f64 / 1_073_741_824.0
        );
        match qb.free_space(None).await? {
            Some(b) => println!("  可用空间: {:.2} GiB", b as f64 / 1_073_741_824.0),
            None => println!("  可用空间: 未上报"),
        }
        for t in list.iter().take(3) {
            println!(
                "   - {} | {:.2}GiB | {} | tags={:?}",
                &t.name.chars().take(48).collect::<String>(),
                t.size as f64 / 1_073_741_824.0,
                t.state,
                t.tags
            );
        }
    } else {
        println!("(跳过 qBit：未设置 QBIT_URL/USER/PASS)");
    }

    if let Ok(key) = std::env::var("MTEAM_API_KEY") {
        println!("\n== m-team: 单次小搜索 (page_size=5) ==");
        let mt = MTeamAdapter::new(key.trim())?;
        let q = SearchQuery {
            page: 1,
            page_size: 5,
            ..Default::default()
        };
        match mt.search(&q).await {
            Ok(list) => {
                println!("  返回 {} 条:", list.len());
                for t in list.iter().take(5) {
                    println!(
                        "   - [{}] {} | {:.2}GiB | free={} 剩余{}s | S/L={}/{}",
                        t.torrent_id,
                        t.name.chars().take(40).collect::<String>(),
                        t.size_gb,
                        t.is_free,
                        t.free_remaining_secs,
                        t.seeders,
                        t.leechers
                    );
                }
            }
            Err(e) => println!("  搜索失败: {e}"),
        }
        match mt.profile().await {
            Ok(Some(p)) => println!(
                "  用户: 上传 {:.2}GiB 下载 {:.2}GiB 分享率 {:.3} 魔力 {:.0}",
                p.uploaded as f64 / 1_073_741_824.0,
                p.downloaded as f64 / 1_073_741_824.0,
                p.ratio,
                p.bonus
            ),
            Ok(None) => println!("  用户信息: 无"),
            Err(e) => println!("  profile 失败: {e}"),
        }
    } else {
        println!("\n(跳过 m-team：未设置 MTEAM_API_KEY)");
    }

    Ok(())
}
