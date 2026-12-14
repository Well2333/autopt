//! autopt 核心纯逻辑：数据模型、规则引擎、价值评分、准入与管理范围判定。
//!
//! 本 crate 不做任何 I/O，便于单元测试（CLAUDE.md §8）。

pub mod adaptive;
pub mod admission;
pub mod bandwidth;
pub mod deadseed;
pub mod file_opt;
pub mod free_window;
pub mod holdings;
pub mod magic;
pub mod model;
pub mod metainfo;
pub mod paid_protection;
pub mod queue;
pub mod relative_admission;
pub mod rules;
pub mod scope;
pub mod scoring;
pub mod tuning;

pub use model::*;
