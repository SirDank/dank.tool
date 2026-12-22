use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

pub fn init_cli_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

pub fn new_log_channel() -> (mpsc::Sender<String>, mpsc::Receiver<String>) {
    mpsc::channel(512)
}
