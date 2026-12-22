use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "dank-tool",
    version,
    about = "Windows software patcher platform & MC scanner"
)]
pub struct Cli {
    /// Force ASCII box-drawing borders (useful for legacy CJK conhost.exe)
    #[arg(long, global = true)]
    pub ascii_borders: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// List available patchers
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show detected status for one or all patchers
    Status {
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Apply a patcher by ID
    Patch {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        dry_run: bool,
        /// Internal flag set when relaunched via UAC ShellExecuteExW
        #[arg(long, hide = true)]
        elevated: bool,
    },
    /// Restore the latest backup / revert a patcher
    Restore {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long, hide = true)]
        elevated: bool,
    },
    /// Run Minecraft Java/Bedrock server scanner
    Scan {
        #[arg(long, default_value = "java")]
        r#type: ScanEdition,
        #[arg(long, default_value = "targeted")]
        mode: ScanMode,
        #[arg(long, default_value_t = 1000)]
        count: u32,
        #[arg(long, default_value_t = 512)]
        concurrency: usize,
        #[arg(long)]
        no_geoip: bool,
        #[arg(long)]
        export: Option<String>,
    },
    /// Check for or apply updates from GitHub Releases
    Update {
        #[arg(long)]
        check: bool,
    },
    /// Read or update settings.json
    Settings {
        #[command(subcommand)]
        action: Option<SettingsAction>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ScanEdition {
    Java,
    Bedrock,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ScanMode {
    Random,
    Targeted,
}

#[derive(Debug, Subcommand)]
pub enum SettingsAction {
    Get { key: String },
    Set { key: String, value: String },
}
