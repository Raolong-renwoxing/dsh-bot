use async_trait::async_trait;
use rand::Rng;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const RECONNECT_BACKOFF_MS: &[u64] = &[250, 1000, 3000, 5000, 10_000, 30_000];
pub const HEALTH_POLL_INTERVAL_MS: u64 = 15_000;
pub const UNHEALTHY_THRESHOLD: usize = 3;
pub const MAX_RECONNECT_ATTEMPTS: usize = 5;

#[async_trait]
pub trait SupervisorTarget: Send + Sync {
    fn is_enabled(&self) -> bool;
    fn is_disconnected_by_other(&self) -> bool;
    fn has_recent_traffic(&self, within_ms: u64) -> bool;
    fn probe_health(&self) -> bool;
    async fn reconnect(&self) -> anyhow::Result<()>;
    fn on_state_note(&self, note: &str, attempts: usize, paused: bool);
}

#[derive(Debug, Clone)]
pub struct SupervisorOptions {
    pub poll_interval_ms: u64,
    pub unhealthy_threshold: usize,
    pub max_attempts: usize,
    pub backoff_ms: Vec<u64>,
    pub jitter_ratio: f64,
}

impl Default for SupervisorOptions {
    fn default() -> Self {
        Self {
            poll_interval_ms: HEALTH_POLL_INTERVAL_MS,
            unhealthy_threshold: UNHEALTHY_THRESHOLD,
            max_attempts: MAX_RECONNECT_ATTEMPTS,
            backoff_ms: RECONNECT_BACKOFF_MS.to_vec(),
            jitter_ratio: 0.2,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SupervisorState {
    pub attempts: usize,
    pub paused: bool,
    pub unhealthy_streak: usize,
    pub stopped: bool,
    pub reconnecting: bool,
    pub retry_scheduled: bool,
}

/// Per-channel health monitor and anti-kick backoff supervisor.
pub struct ChannelSupervisor {
    options: SupervisorOptions,
    state: Arc<Mutex<SupervisorState>>,
    target: Arc<dyn SupervisorTarget>,
}

impl ChannelSupervisor {
    pub fn new(target: Arc<dyn SupervisorTarget>, options: SupervisorOptions) -> Self {
        Self {
            options,
            state: Arc::new(Mutex::new(SupervisorState::default())),
            target,
        }
    }

    pub fn state(&self) -> SupervisorState {
        self.state.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        st.stopped = true;
        st.retry_scheduled = false;
    }

    pub fn start(self: &Arc<Self>) {
        {
            let mut st = self.state.lock().unwrap();
            st.stopped = false;
        }
        let me = self.clone();
        let interval = Duration::from_millis(self.options.poll_interval_ms);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                if me.state().stopped {
                    break;
                }
                let _ = me.tick().await;
            }
        });
    }

    pub async fn force_reconnect(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.attempts = 0;
            st.unhealthy_streak = 0;
            st.paused = false;
            st.retry_scheduled = false;
        }
        self.target.on_state_note("正在手动重连…", 0, false);
        self.run_reconnect().await;
    }

    pub async fn tick(self: &Arc<Self>) -> &'static str {
        let (stopped, reconnecting, paused) = {
            let st = self.state.lock().unwrap();
            (st.stopped, st.reconnecting, st.paused)
        };
        if stopped || !self.target.is_enabled() || reconnecting {
            return "skipped";
        }

        if self.target.is_disconnected_by_other() {
            let attempts = {
                let mut st = self.state.lock().unwrap();
                st.paused = true;
                st.retry_scheduled = false;
                st.attempts
            };
            self.target.on_state_note(
                "检测到另一连接顶号下线（disconnected_event），已暂停自动重连以避免互踢",
                attempts,
                true,
            );
            return "kicked";
        }

        if paused {
            return "paused";
        }

        let healthy = self
            .target
            .has_recent_traffic(self.options.poll_interval_ms * 2)
            || self.target.probe_health();

        if healthy {
            let was_waiting = {
                let mut st = self.state.lock().unwrap();
                let w = st.retry_scheduled;
                st.retry_scheduled = false;
                st.unhealthy_streak = 0;
                st.attempts = 0;
                w
            };
            if was_waiting {
                self.target
                    .on_state_note("退避等待期间已自行恢复，取消本次重连", 0, false);
            } else {
                self.target.on_state_note("连接健康", 0, false);
            }
            return "healthy";
        }

        let (streak, attempts, retry_scheduled) = {
            let mut st = self.state.lock().unwrap();
            st.unhealthy_streak += 1;
            (st.unhealthy_streak, st.attempts, st.retry_scheduled)
        };

        if streak < self.options.unhealthy_threshold {
            self.target.on_state_note(
                &format!(
                    "巡检异常（{}/{}），继续观察",
                    streak, self.options.unhealthy_threshold
                ),
                attempts,
                false,
            );
            return "degraded";
        }

        if retry_scheduled {
            return "scheduled";
        }

        if attempts >= self.options.max_attempts {
            {
                let mut st = self.state.lock().unwrap();
                st.paused = true;
            }
            self.target.on_state_note(
                &format!(
                    "连续 {} 次重连未恢复，已停止自动重连，请手动重连或检查凭据",
                    self.options.max_attempts
                ),
                attempts,
                true,
            );
            return "paused";
        }

        let delay_ms = self.next_delay_ms(attempts);
        let next_attempt = {
            let mut st = self.state.lock().unwrap();
            st.attempts += 1;
            st.retry_scheduled = true;
            st.attempts
        };

        self.target.on_state_note(
            &format!("巡检不健康，将在 {delay_ms}ms 后执行第 {next_attempt} 次重连"),
            next_attempt,
            false,
        );

        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let proceed = {
                let mut st = me.state.lock().unwrap();
                if st.stopped || !st.retry_scheduled {
                    false
                } else {
                    st.retry_scheduled = false;
                    true
                }
            };
            if !proceed || !me.target.is_enabled() {
                return;
            }
            if me.target.probe_health()
                || me.target.has_recent_traffic(me.options.poll_interval_ms)
            {
                let mut st = me.state.lock().unwrap();
                st.unhealthy_streak = 0;
                st.attempts = 0;
                drop(st);
                me.target
                    .on_state_note("退避等待期间已自行恢复，取消本次重连", 0, false);
                return;
            }
            me.run_reconnect().await;
        });

        "scheduled"
    }

    fn next_delay_ms(&self, attempt_idx: usize) -> u64 {
        let base = self
            .options
            .backoff_ms
            .get(attempt_idx)
            .or_else(|| self.options.backoff_ms.last())
            .copied()
            .unwrap_or(30_000);
        let r: f64 = rand::thread_rng().gen_range(-1.0..=1.0);
        let jitter = 1.0 + r * self.options.jitter_ratio;
        ((base as f64 * jitter).round() as u64).max(50)
    }

    async fn run_reconnect(&self) {
        {
            let mut st = self.state.lock().unwrap();
            if st.reconnecting || st.stopped {
                return;
            }
            st.reconnecting = true;
        }
        let res = self.target.reconnect().await;
        let (attempts, paused) = {
            let mut st = self.state.lock().unwrap();
            st.reconnecting = false;
            if res.is_ok() {
                st.unhealthy_streak = 0;
            }
            (st.attempts, st.paused)
        };
        if let Err(err) = res {
            self.target
                .on_state_note(&format!("重连失败：{err}"), attempts, paused);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    struct MockTarget {
        enabled: AtomicBool,
        kicked: AtomicBool,
        healthy: AtomicBool,
    }

    #[async_trait]
    impl SupervisorTarget for MockTarget {
        fn is_enabled(&self) -> bool {
            self.enabled.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn is_disconnected_by_other(&self) -> bool {
            self.kicked.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn has_recent_traffic(&self, _within_ms: u64) -> bool {
            false
        }
        fn probe_health(&self) -> bool {
            self.healthy.load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn reconnect(&self) -> anyhow::Result<()> {
            Ok(())
        }
        fn on_state_note(&self, _note: &str, _attempts: usize, _paused: bool) {}
    }

    #[tokio::test]
    async fn pauses_immediately_on_kick_event() {
        let target = Arc::new(MockTarget {
            enabled: AtomicBool::new(true),
            kicked: AtomicBool::new(true),
            healthy: AtomicBool::new(false),
        });
        let sup = Arc::new(ChannelSupervisor::new(target, SupervisorOptions::default()));
        assert_eq!(sup.tick().await, "kicked");
        assert!(sup.state().paused);
    }
}
