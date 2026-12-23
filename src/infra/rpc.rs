use discord_rich_presence::{DiscordIpc, DiscordIpcClient, activity};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DISCORD_APP_ID: &str = "1028269752386326538";

pub struct RpcHandle {
    tx: Sender<RpcCmd>,
    worker: Option<JoinHandle<()>>,
}

enum RpcCmd {
    State(String),
    Shutdown,
}

impl RpcHandle {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<RpcCmd>();
        let worker = thread::spawn(move || {
            let mut client: Option<DiscordIpcClient> = None;
            let mut last_state = String::from("on the main menu");
            let mut backoff = Duration::from_secs(5);
            let mut next_connect = std::time::Instant::now();
            let start_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            loop {
                let wait = if client.is_none() {
                    next_connect.saturating_duration_since(std::time::Instant::now())
                } else {
                    backoff
                };
                match rx.recv_timeout(wait) {
                    Ok(RpcCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                        if let Some(mut c) = client.take() {
                            let _ = c.close();
                        }
                        break;
                    }
                    Ok(RpcCmd::State(s)) => {
                        last_state = s;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }

                if client.is_none() {
                    if std::time::Instant::now() < next_connect {
                        continue;
                    }
                    let mut c = DiscordIpcClient::new(DISCORD_APP_ID);
                    if c.connect().is_ok() {
                        client = Some(c);
                        backoff = Duration::from_secs(5);
                    } else {
                        next_connect = std::time::Instant::now() + backoff;
                        backoff = (backoff * 2).min(Duration::from_secs(60));
                        continue;
                    }
                }

                if let Some(ref mut c) = client {
                    let details = format!("dank-tool {}", env!("CARGO_PKG_VERSION"));
                    let payload = activity::Activity::new()
                        .details(&details)
                        .state(&last_state)
                        .timestamps(activity::Timestamps::new().start(start_ts));
                    if c.set_activity(payload).is_err() {
                        let _ = c.close();
                        client = None;
                        next_connect = std::time::Instant::now() + Duration::from_secs(10);
                        backoff = Duration::from_secs(10);
                    }
                }
            }
        });
        Self {
            tx,
            worker: Some(worker),
        }
    }

    pub fn set_state(&self, state: impl Into<String>) {
        let _ = self.tx.send(RpcCmd::State(state.into()));
    }
}

impl Drop for RpcHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(RpcCmd::Shutdown);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
