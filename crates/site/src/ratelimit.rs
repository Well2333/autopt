//! 令牌桶限频（spec §12）：保护账号、避免触发站点限频。

use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// 令牌桶。容量 `capacity`，每 `refill_interval` 补 1 个令牌。
pub struct TokenBucket {
    inner: Mutex<Inner>,
    capacity: f64,
    refill_per_sec: f64,
}

struct Inner {
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(capacity: f64, refill_per_sec: f64) -> Self {
        TokenBucket {
            inner: Mutex::new(Inner {
                tokens: capacity,
                last: Instant::now(),
            }),
            capacity,
            refill_per_sec,
        }
    }

    /// 每分钟 N 次的便捷构造。
    pub fn per_minute(n: f64) -> Self {
        TokenBucket::new(n.max(1.0), n / 60.0)
    }

    /// 取一个令牌；不足则异步等待至可用。
    pub async fn acquire(&self) {
        loop {
            let wait = {
                let mut g = self.inner.lock().await;
                self.refill(&mut g);
                if g.tokens >= 1.0 {
                    g.tokens -= 1.0;
                    return;
                }
                let deficit = 1.0 - g.tokens;
                Duration::from_secs_f64(deficit / self.refill_per_sec.max(1e-9))
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// 非阻塞尝试取令牌。
    pub async fn try_acquire(&self) -> bool {
        let mut g = self.inner.lock().await;
        self.refill(&mut g);
        if g.tokens >= 1.0 {
            g.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn refill(&self, inner: &mut Inner) {
        let now = Instant::now();
        let elapsed = now.duration_since(inner.last).as_secs_f64();
        inner.tokens = (inner.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        inner.last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn allows_up_to_capacity_then_blocks() {
        let tb = TokenBucket::new(3.0, 1.0);
        assert!(tb.try_acquire().await);
        assert!(tb.try_acquire().await);
        assert!(tb.try_acquire().await);
        assert!(!tb.try_acquire().await, "第四次应被限");
    }

    #[tokio::test]
    async fn refills_over_time() {
        let tb = TokenBucket::new(1.0, 100.0); // 每秒补 100
        assert!(tb.try_acquire().await);
        assert!(!tb.try_acquire().await);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(tb.try_acquire().await, "补充后应可再取");
    }

    #[tokio::test]
    async fn acquire_waits_but_succeeds() {
        let tb = TokenBucket::new(1.0, 50.0);
        tb.acquire().await; // 用掉
        let start = Instant::now();
        tb.acquire().await; // 需等待 ~20ms
        assert!(start.elapsed() >= Duration::from_millis(10));
    }
}
