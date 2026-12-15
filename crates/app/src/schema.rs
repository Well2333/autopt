//! Rhai 规则上下文的字段参考、使用说明与 AI 提示词模板（spec §20）。

use serde_json::{json, Value};

/// 规则可用字段（自动喂给 WebUI 帮助面板、值控件与 AI 模板）。
///
/// `unit`：值的单位提示，前端据此渲染数值/单位选择器（"secs"/"bytes"/"gib"/"count"/""）。
/// `options`：有限取值集合，前端渲染为下拉选择（如 bool、折扣枚举）。
pub fn field_reference() -> Vec<Value> {
    let f = |name: &str, ty: &str, desc: &str, example: &str, unit: &str, options: &[&str]| {
        json!({
            "name": name, "type": ty, "desc": desc, "example": example,
            "unit": unit, "options": options,
        })
    };
    let bool_opts = &["true", "false"][..];
    vec![
        f("site_id", "string", "站点标识", r#""mteam""#, "", &[]),
        f("torrent_id", "string", "站点种子 ID", r#""123456""#, "", &[]),
        f("name", "string", "种子名", r#""Some.Release""#, "", &[]),
        f("small_descr", "string", "副标题/小描述", r#""中字""#, "", &[]),
        f("size_bytes", "int", "大小", "21474836480", "bytes", &[]),
        f("size_gb", "float", "大小（GiB，派生）", "20.0", "gib", &[]),
        f("created_at", "int", "发布时间 unix 秒（高级）", "1704038400", "", &[]),
        f("age_secs", "int", "距发布时长（派生）", "3600", "secs", &[]),
        f("seeders", "int", "做种人数", "3", "count", &[]),
        f("leechers", "int", "下载人数", "10", "count", &[]),
        f("completed", "int", "完成数(snatched)", "120", "count", &[]),
        f("seeder_leecher_ratio", "float", "做种/下载比（派生）", "0.3", "", &[]),
        f("is_free", "bool", "是否 free/2xfree", "true", "", bool_opts),
        f(
            "discount",
            "string",
            "折扣类型",
            r#""free""#,
            "",
            &["normal", "percent50", "percent70", "free", "free2x"],
        ),
        f("free_remaining_secs", "int", "剩余 free 时长；<=0 无/过期", "41303", "secs", &[]),
        f("category", "string", "站点分区", r#""401""#, "", &[]),
        f("labels", "array<string>", "站点标签", r#"["官方","中字"]"#, "", &[]),
        f("official", "bool", "是否官方种子（魔力加成更高、不受 50 做种上限）", "true", "", bool_opts),
        f("topping_level", "int", "置顶级别", "0", "count", &[]),
        f("imdb", "string", "site_extra：IMDb（若有）", r#""tt123""#, "", &[]),
        // ManagedView（回收场景）专有
        f("uploaded_bytes", "int", "[回收] 累计上传", "1073741824", "bytes", &[]),
        f("ratio", "float", "[回收] 分享率", "1.5", "", &[]),
        f("upload_speed", "int", "[回收] 当前上传速率(B/s)", "1048576", "bytes", &[]),
        f("upload_intent", "bool", "[回收] 明确上行目的", "true", "", &["true", "false"]),
        f("bonus_intent", "bool", "[回收] 明确魔力目的", "false", "", &["true", "false"]),
        f("completed_age_secs", "int", "[回收] 距下载完成的墙钟秒数（未知为 null）", "86400", "secs", &[]),
        f("seeding_secs", "int", "[回收] 已做种时长", "259200", "secs", &[]),
        f("hnr_satisfied", "bool", "[回收] 是否已满足 HnR/最小做种", "true", "", bool_opts),
        f("protected", "bool", "[回收] 是否被保护(免回收)", "false", "", bool_opts),
        f("upload_per_gb", "float", "[回收] 累计上传量÷种子体积(GiB/GiB)", "0.5", "ratio", &[]),
    ]
}

pub const USAGE: &str = r#"用 Rhai 表达式编写规则，必须返回 bool（true=命中）。
- 可用运算符：&& || ! == != < <= > >= ；字符串/数组有 .contains("x")
- 数值单位：大小字段为字节，另有 size_gb（GiB）；时间为秒
- 单位助手函数：gb(30.0) mb(700.0) tb(1.0) hours(24.0) days(3.0) —— 返回对应字节/秒
- 沙箱限制：无文件/网络访问，有操作数与求值时长上限；只能写表达式（无循环/函数定义）
示例：is_free && size_gb < 30.0 && seeders < 5 && free_remaining_secs > hours(24.0)"#;

/// 可复制给 AI 助手代写脚本的提示词模板（内联当前字段表）。
pub fn ai_prompt_template() -> String {
    let mut fields = String::new();
    for f in field_reference() {
        fields.push_str(&format!(
            "- {} ({}): {}（例 {}）\n",
            f["name"].as_str().unwrap_or(""),
            f["type"].as_str().unwrap_or(""),
            f["desc"].as_str().unwrap_or(""),
            f["example"].as_str().unwrap_or(""),
        ));
    }
    format!(
        r#"你是帮我为 PT 养种工具 autopt 编写筛选规则的助手。规则用 Rhai 表达式编写，必须返回一个 bool（true=命中）。只能使用下列上下文变量（不得臆造字段）：

{fields}
约束：
- 只返回 bool；不要访问文件/网络；保持简单可读，关键处加注释。
- 数值单位以字段说明为准（大小为字节，另有 size_gb；时间为秒）；可用助手 gb()/mb()/tb()/hours()/days()。
我的目标：<用自然语言描述，例如「只要 free 且剩余 free>24h、体积<30GB、做种人数<5」>。
请只输出 Rhai 表达式本身。"#
    )
}
