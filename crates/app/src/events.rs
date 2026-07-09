//! SSE 事件（spec §13）。

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub ts: i64,
    pub level: String,
    pub msg: String,
}

impl Event {
    pub fn now(level: &str, msg: impl Into<String>) -> Self {
        Event {
            ts: crate::util::now_secs(),
            level: level.into(),
            msg: msg.into(),
        }
    }
}
