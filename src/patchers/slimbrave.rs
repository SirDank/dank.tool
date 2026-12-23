use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};
use crate::config::atomic_write_json;

#[cfg_attr(not(windows), allow(dead_code))]
pub const BRAVE_POLICY_KEY: &str = r"SOFTWARE\Policies\BraveSoftware\Brave";
const DEFAULT_DOH_TEMPLATE: &str = "https://cloudflare-dns.com/dns-query";

pub static META: PatcherMeta = PatcherMeta {
    id: "slimbrave",
    name: "SlimBrave (Native TUI)",
    description: "Clean-room Brave policy configurator inside dank-tool (2026 Brave/GenAI ADMX, delta revert).",
    category: Category::Debloat,
    upstream_repo: Some("ltx0101/SlimBrave"),
    needs_admin: true,
    forbids_admin: false,
    supports_restore: true,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyValue {
    Dword(u32),
    String(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyEntry {
    pub name: String,
    pub value: PolicyValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaRecord {
    pub name: String,
    pub existed: bool,
    pub previous: Option<PolicyValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyGroup {
    Telemetry,
    Privacy,
    BraveFeatures,
    Performance,
}

impl PolicyGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Telemetry => "Telemetry Reporting",
            Self::Privacy => "Privacy & Security",
            Self::BraveFeatures => "Brave Features & GenAI",
            Self::Performance => "Performance & Bloat",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum OptionKind {
    Dword(u32),
    Str(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct PolicyOption {
    pub group: PolicyGroup,
    pub key: &'static str,
    pub label: &'static str,
    pub kind: OptionKind,
    pub balanced_default: bool,
}

/// Clean-room catalog of safe Brave + 2026 GenAI policies.
/// Explicitly omits broken `BraveShieldsDisabledForUrls`, deprecated `EnableDoNotTrack`,
/// and conflicting dual Incognito checkboxes (Incognito & DoH are dedicated 3/4-state selectors).
pub const CATALOG: &[PolicyOption] = &[
    // Telemetry
    PolicyOption {
        group: PolicyGroup::Telemetry,
        key: "MetricsReportingEnabled",
        label: "Disable Metrics Reporting",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Telemetry,
        key: "SafeBrowsingExtendedReportingEnabled",
        label: "Disable Safe Browsing Reporting",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Telemetry,
        key: "UrlKeyedAnonymizedDataCollectionEnabled",
        label: "Disable URL Data Collection",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Telemetry,
        key: "FeedbackSurveysEnabled",
        label: "Disable Feedback Surveys",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    // Privacy & Security
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "SafeBrowsingProtectionLevel",
        label: "Disable Safe Browsing (opt-in)",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "AutofillAddressEnabled",
        label: "Disable Autofill (Addresses)",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "AutofillCreditCardEnabled",
        label: "Disable Autofill (Cards)",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "PasswordManagerEnabled",
        label: "Disable Password Manager",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "BrowserSignin",
        label: "Disable Browser Sign-in",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "WebRtcIPHandling",
        label: "Block WebRTC IP Leak",
        kind: OptionKind::Str("disable_non_proxied_udp"),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "QuicAllowed",
        label: "Disable QUIC Protocol",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "BlockThirdPartyCookies",
        label: "Block Third-Party Cookies",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "ForceGoogleSafeSearch",
        label: "Force Google SafeSearch",
        kind: OptionKind::Dword(1),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Privacy,
        key: "IPFSEnabled",
        label: "Disable IPFS",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    // Brave Features & GenAI (2026 ADMX)
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveRewardsDisabled",
        label: "Disable Brave Rewards",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveWalletDisabled",
        label: "Disable Brave Wallet",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveVPNDisabled",
        label: "Disable Brave VPN",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveAIChatEnabled",
        label: "Disable Brave AI Chat (Leo)",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveNewsDisabled",
        label: "Disable Brave News",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveTalkDisabled",
        label: "Disable Brave Talk",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveP3AEnabled",
        label: "Disable Brave P3A",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveStatsPingEnabled",
        label: "Disable Brave Stats Ping",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "BraveWebDiscoveryEnabled",
        label: "Disable Web Discovery",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "TorDisabled",
        label: "Disable Tor",
        kind: OptionKind::Dword(1),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "SyncDisabled",
        label: "Disable Sync",
        kind: OptionKind::Dword(1),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "GenAILocalFoundationalModelSettings",
        label: "Disable Local GenAI Model",
        kind: OptionKind::Dword(1),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::BraveFeatures,
        key: "DevToolsGenAiSettings",
        label: "Disable DevTools GenAI",
        kind: OptionKind::Dword(2),
        balanced_default: true,
    },
    // Performance & Bloat
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "BackgroundModeEnabled",
        label: "Disable Background Mode",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "MediaRecommendationsEnabled",
        label: "Disable Media Recommendations",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "ShoppingListEnabled",
        label: "Disable Shopping List",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "AlwaysOpenPdfExternally",
        label: "Always Open PDF Externally",
        kind: OptionKind::Dword(1),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "TranslateEnabled",
        label: "Disable Translate",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "SpellcheckEnabled",
        label: "Disable Spellcheck",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "PromotionsEnabled",
        label: "Disable Promotions",
        kind: OptionKind::Dword(0),
        balanced_default: true,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "SearchSuggestEnabled",
        label: "Disable Search Suggestions",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "PrintingEnabled",
        label: "Disable Printing",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "DefaultBrowserSettingEnabled",
        label: "Disable Default Browser Prompt",
        kind: OptionKind::Dword(0),
        balanced_default: false,
    },
    PolicyOption {
        group: PolicyGroup::Performance,
        key: "DeveloperToolsDisabled",
        label: "Disable Developer Tools",
        kind: OptionKind::Dword(1),
        balanced_default: false,
    },
];

/// Single 3-state Incognito enum replacing conflicting upstream checkboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncognitoMode {
    Default,
    Disable, // 1
    Force,   // 2
}

impl IncognitoMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Disable => "Disable (1)",
            Self::Force => "Force (2)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Default => Self::Disable,
            Self::Disable => Self::Force,
            Self::Force => Self::Default,
        }
    }
}

/// Strict Chromium `DnsOverHttpsMode` values (never `"custom"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DohMode {
    Unset,
    Off,
    Automatic,
    Secure,
}

impl DohMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unset => "Unset",
            Self::Off => "off",
            Self::Automatic => "automatic",
            Self::Secure => "secure (Cloudflare)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Unset => Self::Off,
            Self::Off => Self::Automatic,
            Self::Automatic => Self::Secure,
            Self::Secure => Self::Unset,
        }
    }
}

/// Interactive SlimBrave state owned by the Ratatui TUI view.
#[derive(Debug, Clone)]
pub struct SlimBraveState {
    pub enabled: Vec<bool>,
    pub incognito: IncognitoMode,
    pub doh: DohMode,
    pub cursor: usize,
}

impl SlimBraveState {
    pub fn balanced() -> Self {
        Self {
            enabled: CATALOG.iter().map(|o| o.balanced_default).collect(),
            incognito: IncognitoMode::Default,
            doh: DohMode::Automatic,
            cursor: 0,
        }
    }

    pub fn max_privacy() -> Self {
        Self {
            enabled: CATALOG
                .iter()
                .map(|o| o.key != "DeveloperToolsDisabled" && o.key != "PrintingEnabled")
                .collect(),
            incognito: IncognitoMode::Default,
            doh: DohMode::Off,
            cursor: 0,
        }
    }

    pub fn clear() -> Self {
        Self {
            enabled: vec![false; CATALOG.len()],
            incognito: IncognitoMode::Default,
            doh: DohMode::Unset,
            cursor: 0,
        }
    }

    /// Total selectable rows: CATALOG items + Incognito + DoH.
    pub fn row_count(&self) -> usize {
        CATALOG.len() + 2
    }

    pub fn toggle_current(&mut self) {
        if self.cursor < CATALOG.len() {
            self.enabled[self.cursor] = !self.enabled[self.cursor];
        } else if self.cursor == CATALOG.len() {
            self.incognito = self.incognito.next();
        } else {
            self.doh = self.doh.next();
        }
    }

    pub fn to_entries(&self) -> Vec<PolicyEntry> {
        let mut out = Vec::new();
        for (opt, &on) in CATALOG.iter().zip(&self.enabled) {
            if on {
                let value = match opt.kind {
                    OptionKind::Dword(v) => PolicyValue::Dword(v),
                    OptionKind::Str(s) => PolicyValue::String(s.into()),
                };
                out.push(PolicyEntry {
                    name: opt.key.into(),
                    value,
                });
            }
        }
        match self.incognito {
            IncognitoMode::Default => {}
            IncognitoMode::Disable => out.push(PolicyEntry {
                name: "IncognitoModeAvailability".into(),
                value: PolicyValue::Dword(1),
            }),
            IncognitoMode::Force => out.push(PolicyEntry {
                name: "IncognitoModeAvailability".into(),
                value: PolicyValue::Dword(2),
            }),
        }
        match self.doh {
            DohMode::Unset => {}
            DohMode::Off => out.push(PolicyEntry {
                name: "DnsOverHttpsMode".into(),
                value: PolicyValue::String("off".into()),
            }),
            DohMode::Automatic => out.push(PolicyEntry {
                name: "DnsOverHttpsMode".into(),
                value: PolicyValue::String("automatic".into()),
            }),
            DohMode::Secure => {
                out.push(PolicyEntry {
                    name: "DnsOverHttpsMode".into(),
                    value: PolicyValue::String("secure".into()),
                });
                out.push(PolicyEntry {
                    name: "DnsOverHttpsTemplates".into(),
                    value: PolicyValue::String(DEFAULT_DOH_TEMPLATE.into()),
                });
            }
        }
        out
    }
}

pub fn balanced_privacy_preset() -> Vec<PolicyEntry> {
    SlimBraveState::balanced().to_entries()
}

pub fn save_pending(data_dir: &Path, entries: &[PolicyEntry]) -> Result<PathBuf> {
    validate_policies(entries)?;
    let p = pending_path(data_dir);
    atomic_write_json(&p, entries)?;
    Ok(p)
}

fn pending_path(data_dir: &Path) -> PathBuf {
    data_dir.join("slimbrave_pending.json")
}

/// Validates policy safety invariants before writing to HKLM.
pub fn validate_policies(entries: &[PolicyEntry]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    let mut has_doh_templates = false;
    let mut doh_secure = false;
    for e in entries {
        let key_lower = e.name.to_ascii_lowercase();
        if !seen.insert(key_lower.clone()) {
            bail!("duplicate policy key '{}' rejected", e.name);
        }
        if key_lower == "braveshieldsdisabledforurls" {
            bail!("refusing unsafe policy BraveShieldsDisabledForUrls");
        }
        if key_lower == "enabledonottrack" {
            bail!("refusing deprecated policy EnableDoNotTrack");
        }
        if key_lower == "dnsoverhttpsmode"
            && let PolicyValue::String(ref mode) = e.value
        {
            let mode_lower = mode.to_ascii_lowercase();
            if !matches!(mode_lower.as_str(), "off" | "automatic" | "secure") {
                bail!("invalid DnsOverHttpsMode '{mode}' (allowed: off, automatic, secure)");
            }
            doh_secure = mode_lower == "secure";
        }
        if key_lower == "dnsoverhttpstemplates"
            && let PolicyValue::String(ref t) = e.value
            && !t.trim().is_empty()
        {
            has_doh_templates = true;
        }
    }
    if doh_secure && !has_doh_templates {
        bail!("DnsOverHttpsMode='secure' requires non-empty DnsOverHttpsTemplates");
    }
    Ok(())
}

fn delta_path(data_dir: &Path) -> PathBuf {
    data_dir
        .join("backups")
        .join(META.id)
        .join("registry_delta.json")
}

#[cfg(windows)]
fn query_existing_value(name: &str) -> Option<PolicyValue> {
    use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    if let Some(d) = super::read_reg_dword(HKEY_LOCAL_MACHINE, BRAVE_POLICY_KEY, name) {
        return Some(PolicyValue::Dword(d));
    }
    super::read_reg_string(HKEY_LOCAL_MACHINE, BRAVE_POLICY_KEY, name).map(PolicyValue::String)
}

#[cfg(windows)]
fn set_policy_value(name: &str, value: &PolicyValue) -> Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegSetValueExW,
    };

    let sub_w: Vec<u16> = OsStr::new(BRAVE_POLICY_KEY)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let val_w: Vec<u16> = OsStr::new(name).encode_wide().chain(Some(0)).collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `sub_w` is NUL-terminated UTF-16 and `hkey` receives the opened/created key handle.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            sub_w.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        bail!("RegCreateKeyExW failed for {name}: error {rc}");
    }
    let write_rc = match value {
        // SAFETY: `hkey` is a valid opened key handle, `val_w` is NUL-terminated UTF-16, and `v` is 4 bytes.
        PolicyValue::Dword(v) => unsafe {
            RegSetValueExW(
                hkey,
                val_w.as_ptr(),
                0,
                REG_DWORD,
                (v as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        },
        PolicyValue::String(s) => {
            let s_w: Vec<u16> = OsStr::new(s).encode_wide().chain(Some(0)).collect();
            // SAFETY: `hkey` is valid and both `val_w` and `s_w` are NUL-terminated UTF-16 buffers.
            unsafe {
                RegSetValueExW(
                    hkey,
                    val_w.as_ptr(),
                    0,
                    REG_SZ,
                    s_w.as_ptr().cast(),
                    (s_w.len() * 2) as u32,
                )
            }
        }
    };
    // SAFETY: `hkey` was returned by `RegCreateKeyExW` with rc == 0 and is closed once here.
    unsafe { RegCloseKey(hkey) };
    if write_rc != 0 {
        bail!("RegSetValueExW failed for {name}: error {write_rc}");
    }
    Ok(())
}

#[cfg(windows)]
fn delete_policy_value(name: &str) -> Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    };

    let sub_w: Vec<u16> = OsStr::new(BRAVE_POLICY_KEY)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let val_w: Vec<u16> = OsStr::new(name).encode_wide().chain(Some(0)).collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `sub_w` is NUL-terminated UTF-16.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            sub_w.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    } != 0
    {
        return Ok(());
    }
    // SAFETY: `hkey` is a valid opened key handle and `val_w` is NUL-terminated UTF-16.
    let del_rc = unsafe { RegDeleteValueW(hkey, val_w.as_ptr()) };
    // SAFETY: `hkey` was opened by `RegOpenKeyExW` and is closed once here.
    unsafe { RegCloseKey(hkey) };
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    if del_rc != 0 && del_rc != ERROR_FILE_NOT_FOUND {
        bail!("RegDeleteValueW failed for {name}: error {del_rc}");
    }
    Ok(())
}

fn detect_brave_exe() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"),
        PathBuf::from(r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("BraveSoftware")
                .join("Brave-Browser")
                .join("Application")
                .join("brave.exe"),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub struct SlimBravePatcher;

impl Patcher for SlimBravePatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            let exe = detect_brave_exe();
            let has_delta = delta_path(&ctx.data_dir).is_file();
            match (exe, has_delta) {
                (Some(p), true) => PatchStatus::Patched {
                    version: None,
                    path: Some(p),
                },
                (Some(p), false) => PatchStatus::Installed {
                    version: None,
                    path: Some(p),
                },
                (None, true) => PatchStatus::Patched {
                    version: None,
                    path: None,
                },
                (None, false) => PatchStatus::NotInstalled,
            }
        })
    }

    fn apply<'a>(
        &'a self,
        ctx: &'a PatchContext,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            let data_dir = ctx.data_dir.clone();
            let pending = pending_path(&data_dir);
            let entries: Vec<PolicyEntry> = tokio::task::spawn_blocking(move || -> Result<_> {
                if pending.is_file() {
                    Ok(serde_json::from_slice(&std::fs::read(&pending)?)?)
                } else {
                    Ok(balanced_privacy_preset())
                }
            })
            .await
            .context("slimbrave read panicked")??;
            validate_policies(&entries)?;

            if dry_run {
                return Ok(PatchReport {
                    summary: format!(
                        "[dry-run] Would apply {} Brave HKLM policies with JSON delta backup",
                        entries.len()
                    ),
                    warnings: vec![],
                });
            }
            if !crate::elevation::is_elevated() {
                bail!("SlimBrave HKLM policy writes require administrator privileges");
            }

            #[cfg(windows)]
            {
                let entries_c = entries.clone();
                let log_tx = ctx.log_tx.clone();
                let pending_rm = pending_path(&data_dir);
                let dp = delta_path(&data_dir);
                tokio::task::spawn_blocking(move || -> Result<()> {
                    if !dp.is_file() {
                        let mut all_keys: Vec<String> =
                            CATALOG.iter().map(|o| o.key.into()).collect();
                        for extra in [
                            "IncognitoModeAvailability",
                            "DnsOverHttpsMode",
                            "DnsOverHttpsTemplates",
                        ] {
                            all_keys.push(extra.into());
                        }
                        let deltas: Vec<DeltaRecord> = all_keys
                            .into_iter()
                            .map(|name| {
                                let prev = query_existing_value(&name);
                                DeltaRecord {
                                    name,
                                    existed: prev.is_some(),
                                    previous: prev,
                                }
                            })
                            .collect();
                        atomic_write_json(&dp, &deltas)?;
                    }

                    // Write selected policies and remove any unselected catalog keys.
                    let selected: std::collections::HashSet<String> = entries_c
                        .iter()
                        .map(|e| e.name.to_ascii_lowercase())
                        .collect();
                    for opt in CATALOG {
                        if !selected.contains(&opt.key.to_ascii_lowercase()) {
                            delete_policy_value(opt.key)?;
                        }
                    }
                    for extra in [
                        "IncognitoModeAvailability",
                        "DnsOverHttpsMode",
                        "DnsOverHttpsTemplates",
                    ] {
                        if !selected.contains(&extra.to_ascii_lowercase()) {
                            delete_policy_value(extra)?;
                        }
                    }
                    for entry in &entries_c {
                        set_policy_value(&entry.name, &entry.value)?;
                        let _ = log_tx.try_send(format!("[slimbrave] set {}", entry.name));
                    }
                    if pending_rm.is_file() {
                        let _ = std::fs::remove_file(pending_rm);
                    }
                    Ok(())
                })
                .await
                .context("slimbrave apply panicked")??;
            }
            Ok(PatchReport {
                summary: format!("Applied {} Brave policies (exact delta saved)", entries.len()),
                warnings: vec![
                    "Restart Brave. 'Managed by your organization' is expected while local policies are active."
                        .into(),
                ],
            })
        })
    }

    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            if !crate::elevation::is_elevated() {
                bail!("Restoring Brave HKLM policies requires administrator privileges");
            }
            let dp = delta_path(&ctx.data_dir);
            let count = tokio::task::spawn_blocking(move || -> Result<usize> {
                if !dp.is_file() {
                    bail!("no SlimBrave delta backup found at {}", dp.display());
                }
                let deltas: Vec<DeltaRecord> = serde_json::from_slice(&std::fs::read(&dp)?)?;

                #[cfg(windows)]
                for rec in &deltas {
                    if rec.existed
                        && let Some(ref prev) = rec.previous
                    {
                        set_policy_value(&rec.name, prev)?;
                    } else {
                        delete_policy_value(&rec.name)?;
                    }
                }
                std::fs::remove_file(&dp)?;
                Ok(deltas.len())
            })
            .await
            .context("slimbrave restore panicked")??;
            Ok(PatchReport {
                summary: format!(
                    "Reverted {count} owned Brave policies (other policies untouched)"
                ),
                warnings: vec![],
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_passes_safety_invariants() {
        let preset = balanced_privacy_preset();
        assert!(validate_policies(&preset).is_ok());
        assert!(
            !preset
                .iter()
                .any(|p| p.name == "BraveShieldsDisabledForUrls")
        );
        assert!(!preset.iter().any(|p| p.name == "EnableDoNotTrack"));
        assert!(
            validate_policies(&[PolicyEntry {
                name: "DnsOverHttpsMode".into(),
                value: PolicyValue::String("custom".into()),
            }])
            .is_err()
        );
        assert!(
            validate_policies(&[PolicyEntry {
                name: "BraveShieldsDisabledForUrls".into(),
                value: PolicyValue::String("[]".into()),
            }])
            .is_err()
        );
        assert!(
            validate_policies(&[PolicyEntry {
                name: "DnsOverHttpsMode".into(),
                value: PolicyValue::String("secure".into()),
            }])
            .is_err()
        );
        assert!(
            validate_policies(&[
                PolicyEntry {
                    name: "DnsOverHttpsMode".into(),
                    value: PolicyValue::String("secure".into()),
                },
                PolicyEntry {
                    name: "DnsOverHttpsTemplates".into(),
                    value: PolicyValue::String(DEFAULT_DOH_TEMPLATE.into()),
                },
            ])
            .is_ok()
        );
    }

    #[test]
    fn slimbrave_state_presets_and_secure_doh_emit_templates() {
        let mut st = SlimBraveState::balanced();
        st.doh = DohMode::Secure;
        st.incognito = IncognitoMode::Force;
        let entries = st.to_entries();
        assert!(validate_policies(&entries).is_ok());
        assert!(entries.iter().any(|e| e.name == "DnsOverHttpsTemplates"));
        assert!(
            entries
                .iter()
                .any(|e| e.name == "IncognitoModeAvailability" && e.value == PolicyValue::Dword(2))
        );
        assert!(SlimBraveState::clear().to_entries().is_empty());
        assert!(validate_policies(&SlimBraveState::max_privacy().to_entries()).is_ok());
    }

    #[test]
    fn validate_policies_blocks_case_bypass_and_duplicates() {
        assert!(
            validate_policies(&[PolicyEntry {
                name: "braveshieldsdisabledforurls".into(),
                value: PolicyValue::String("[]".into()),
            }])
            .is_err()
        );
        assert!(
            validate_policies(&[PolicyEntry {
                name: "enabledonottrack".into(),
                value: PolicyValue::Dword(1),
            }])
            .is_err()
        );
        assert!(
            validate_policies(&[PolicyEntry {
                name: "dnsoverhttpsmode".into(),
                value: PolicyValue::String("CUSTOM".into()),
            }])
            .is_err()
        );
        assert!(
            validate_policies(&[
                PolicyEntry {
                    name: "MetricsReportingEnabled".into(),
                    value: PolicyValue::Dword(0),
                },
                PolicyEntry {
                    name: "metricsreportingenabled".into(),
                    value: PolicyValue::Dword(1),
                },
            ])
            .is_err()
        );
        assert!(
            validate_policies(&[PolicyEntry {
                name: "DNSOVERHTTPSMODE".into(),
                value: PolicyValue::String("SECURE".into()),
            }])
            .is_err()
        );
    }
}
