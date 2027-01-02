//! Configuration and XDG paths for the Thunderhead backend.
//!
//! Port of `backend/internal/config/config.go`: the command-line flags, the
//! optional `config.json`, the built-in provider/model catalog and the XDG
//! base directories (with the `--data-dir` single-root override).
//!
//! The Go package keeps its resolved state in a global (`rt`) guarded by a
//! mutex and exposes package-level getters (`GetDataDir`, ...). This crate
//! mirrors that with a `OnceLock<RwLock<Config>>`: [`load_config`] resolves
//! everything from the process environment and the installed [`CliArgs`], and
//! the getters read the snapshot back. For tests and embedders that need an
//! isolated instance, [`Config::load`] returns a fresh snapshot without
//! touching the global.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

pub mod container;

/// Path of the embedded font inside Go's `config.Fonts` embed.FS.
pub const FONT_ASSET_PATH: &str = "assets/fonts/JetBrainsMono-Regular.ttf";

static FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// The embedded JetBrains Mono Regular font (Go:
/// `config.Fonts.ReadFile("assets/fonts/JetBrainsMono-Regular.ttf")`).
pub fn fonts() -> &'static [u8] {
    FONT_BYTES
}

/// The provider order used before a config file extends the catalog.
pub const DEFAULT_PROVIDER_ORDER: [&str; 9] = [
    "deepseek", "zai", "gemini", "openai", "anthropic", "qwen", "minimax", "groq", "openrouter",
];

/// Credentials and model list for a single provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCredentials {
    #[serde(rename = "apiKey", default)]
    pub api_key: String,
    #[serde(rename = "baseUrl", default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(rename = "freeModels", default, skip_serializing_if = "Vec::is_empty")]
    pub free_models: Vec<String>,
}

/// Controls persistent session logging.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
}

/// Controls persistent artifact storage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactsConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
}

/// The `telegram` object as written in `config.json`: `enabled` may be left
/// out, in which case the bot runs when a token is configured.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTelegramConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(rename = "allowedUserIds", default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_user_ids: Vec<i64>,
    /// The Thunderhead account the bot acts as (the user id saved it from the
    /// settings); empty = the first registered user (the single-user default).
    #[serde(rename = "userId", default, skip_serializing_if = "String::is_empty")]
    pub user_id: String,
}

impl FileTelegramConfig {
    /// Whether every field is at its default (used to skip an empty
    /// `telegram` object in the generated starter config).
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.token.is_empty()
            && self.allowed_user_ids.is_empty()
            && self.user_id.is_empty()
    }
}

/// The resolved private Telegram bot configuration.
///
/// `token` comes from `telegram.token` in `config.json` or, when set, from
/// the `TELEGRAM_BOT_TOKEN` environment variable (which wins). `enabled`
/// honours an explicit `telegram.enabled`; when the key is omitted the bot is
/// enabled whenever a token is configured.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(rename = "allowedUserIds", default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_user_ids: Vec<i64>,
    /// The Thunderhead account the bot acts as (empty = the first user).
    #[serde(rename = "userId", default, skip_serializing_if = "String::is_empty")]
    pub user_id: String,
}

/// The system (pre-account) XDG roots: config, data, state, cache.
fn xdg_base_dirs() -> (String, String, String, String) {
    let config = join_paths(&[&xdg_home("XDG_CONFIG_HOME", ".config"), "thunderhead"]);
    let data = join_paths(&[&xdg_home("XDG_DATA_HOME", ".local/share"), "thunderhead"]);
    let state = join_paths(&[&xdg_home("XDG_STATE_HOME", ".local/state"), "thunderhead"]);
    let cache = join_paths(&[&xdg_home("XDG_CACHE_HOME", ".cache"), "thunderhead"]);
    (config, data, state, cache)
}

static ACTIVE_ACCOUNT: OnceLock<RwLock<String>> = OnceLock::new();

fn account_slot() -> &'static RwLock<String> {
    ACTIVE_ACCOUNT.get_or_init(|| RwLock::new(String::new()))
}

/// The account whose per-account directories are active ("" before any login).
pub fn active_account() -> String {
    account_slot().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The per-account directory name: a filesystem-safe hash of the username —
/// lowercase hex of SHA-256("thunderhead-user:<username>"), first 16 bytes
/// (32 chars, only 0-9a-f: no path separators, no case-folding or length
/// problems on any filesystem).
pub fn user_hash(username: &str) -> String {
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        format!("thunderhead-user:{}", username.trim()).as_bytes(),
    );
    hex_encode(&digest.as_ref()[..16])
}

/// The optional JSON configuration file (`config.json`).
///
/// Go tags `logging`/`artifacts` with `omitempty`, which has no effect on
/// non-pointer structs, so both are always serialized here as well.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileConfig {
    #[serde(rename = "defaultProvider", default, skip_serializing_if = "String::is_empty")]
    pub default_provider: String,
    #[serde(rename = "defaultModel", default, skip_serializing_if = "String::is_empty")]
    pub default_model: String,
    #[serde(default)]
    pub logging: LoggingConfig,
    #[serde(default)]
    pub artifacts: ArtifactsConfig,
    #[serde(default, skip_serializing_if = "FileTelegramConfig::is_empty")]
    pub telegram: FileTelegramConfig,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, ProviderCredentials>,
}

/// Describes a model and whether its provider has credentials configured.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    #[serde(rename = "hasCredentials")]
    pub has_credentials: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub free: bool,
    #[serde(rename = "thinkingLevels", default, skip_serializing_if = "Option::is_none")]
    pub thinking_levels: Option<Vec<String>>,
    #[serde(
        rename = "defaultThinkingLevel",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub default_thinking_level: String,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// The active/default LLM configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LLMConfig {
    pub provider: String,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
}

/// Supported thinking/reasoning levels (lowest to highest) for a thinking
/// model, or `None` if the model is not a thinking model.
///
/// The values are the OpenAI-compatible `reasoning_effort` values documented
/// at <https://ai.google.dev/gemini-api/docs/thinking> (Gemini) and each
/// provider's own documentation for the rest. Thinking cannot be turned off
/// for Gemini 3/4 models.
pub fn thinking_levels_for_model(model: &str) -> Option<Vec<String>> {
    let levels: &[&str] = match model {
        "gemini-4-neon" | "gemini-4-hydrogen" => &["low", "medium", "high", "xhigh"],
        "gemini-4-carbon" | "gemini-3.8-flash" | "gemini-2.5-pro" => &["low", "medium", "high"],
        "gemini-2.5-flash" => &["none", "low", "medium", "high"],
        "gemini-3.5-flash-lite" => &["minimal", "low", "medium", "high"],
        "gpt-6.2-sol" | "o3-mini" => &["low", "medium", "high"],
        "claude-sonnet-5-5" => &["low", "medium", "high"],
        "claude-opus-4-6" => &["low", "medium", "high", "max"],
        "deepseek-reasoner" => &["low", "medium", "high"],
        "glm-5.3" | "glm-5.3-flash" => &["low", "medium", "high"],
        "qwen4-max" | "qwen3.8-flash" => &["low", "medium", "high"],
        "MiniMax-M3.1" => &["low", "medium", "high"],
        _ => return None,
    };
    Some(levels.iter().map(|s| (*s).to_string()).collect())
}

/// The built-in provider catalog: base URL and models for every provider the
/// backend knows about.
pub fn default_provider_catalog() -> BTreeMap<String, ProviderCredentials> {
    let mut map = BTreeMap::new();
    let mut add = |name: &str, base_url: &str, models: &[&str], free: &[&str]| {
        map.insert(
            name.to_string(),
            ProviderCredentials {
                api_key: String::new(),
                base_url: base_url.to_string(),
                models: models.iter().map(|s| (*s).to_string()).collect(),
                free_models: free.iter().map(|s| (*s).to_string()).collect(),
            },
        );
    };
    add(
        "deepseek",
        "https://api.deepseek.com/v1",
        &["deepseek-flash", "deepseek-chat", "deepseek-reasoner"],
        &[],
    );
    add(
        "zai",
        "https://api.z.ai/api/paas/v4",
        &["glm-5.3", "glm-5.3-flash", "glm-4-flash"],
        &[],
    );
    // OpenAI-compatible endpoint (https://ai.google.dev/gemini-api/docs/openai).
    // gemini-2.5-flash / gemini-2.5-pro are deprecated and access to them is
    // limited to projects that used them before, so they return 404 for new
    // projects and are no longer part of the catalog.
    add(
        "gemini",
        "https://generativelanguage.googleapis.com/v1beta/openai/",
        &["gemini-4-hydrogen", "gemini-3.8-flash", "gemini-4-neon", "gemini-4-carbon"],
        &[],
    );
    add(
        "openai",
        "https://api.openai.com/v1",
        &["gpt-6.2-sol", "gpt-4o", "o3-mini"],
        &[],
    );
    add(
        "anthropic",
        "https://api.anthropic.com/v1/",
        &["claude-sonnet-5-5", "claude-opus-4-6"],
        &[],
    );
    add(
        "qwen",
        "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        &["qwen4-max", "qwen-vl-max", "qwen3.8-flash"],
        &[],
    );
    add(
        "minimax",
        "https://api.minimax.io/v1",
        &["MiniMax-M3.1-Flash", "MiniMax-M3.1"],
        &[],
    );
    add(
        "groq",
        "https://api.groq.com/openai/v1",
        &[
            "openai/gpt-oss-120b",
            "moonshotai/kimi-k2-instruct",
            "qwen/qwen3.8-27b",
            "openai/gpt-oss-20b",
        ],
        &[],
    );
    let openrouter_models = [
        "z-ai/glm-5.3:free",
        "nvidia/nemotron-3-ultra-550b-a55b:free",
        "nvidia/nemotron-3.5-super-vl:free",
        "meta/muse-ember-1.1:free",
        "nvidia/nemotron-3.5-lightning:free",
        "google/gemma-4-31b-it:free",
    ];
    add("openrouter", "https://openrouter.ai/api/v1", &openrouter_models, &openrouter_models);
    map
}

/// The built-in provider order (before a config file adds custom providers).
pub fn default_provider_order() -> Vec<String> {
    DEFAULT_PROVIDER_ORDER.iter().map(|s| (*s).to_string()).collect()
}

/// Errors returned while loading configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    ReadConfigFile {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config file {path}: {source}")]
    ParseConfigFile {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("unknown flag: -{0}")]
    UnknownFlag(String),
    #[error("flag -{name} needs a value")]
    MissingValue { name: String },
    #[error("invalid value {value:?} for flag -{name}: {reason}")]
    InvalidValue { name: String, value: String, reason: String },
    #[error("config.json is encrypted and locked: log in to unlock it")]
    ConfigLocked,
    #[error("config.json crypto: {0}")]
    ConfigCrypto(String),
}

/// Command-line flags, mirroring the Go package-level `flag.*` variables and
/// their defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct CliArgs {
    /// `-ip`: server bind IP address (default `127.0.0.1`).
    pub bind_ip: String,
    /// `-port`: server port (default `8080`).
    pub bind_port: u16,
    /// `-display`: X11 display to use (default `:0`).
    pub display: String,
    /// `-dpi`: screen resolution in dots per inch (default `72`).
    pub dpi: f64,
    /// `-fontfile`: filename of the TTF font.
    pub fontfile: String,
    /// `-hinting`: `none` | `full` (default `none`).
    pub hinting: String,
    /// `-size`: font size in points (default `9`).
    pub size: f64,
    /// `-spacing`: line spacing (default `1.5`).
    pub spacing: f64,
    /// `-whiteonblack`: white text on a black background (default `false`).
    pub wonb: bool,
    /// `-provider`: LLM provider to use.
    pub provider: String,
    /// `-key`: LLM API key.
    pub api_key: String,
    /// `-model`: LLM model name.
    pub model: String,
    /// `-base-url`: LLM base URL (optional).
    pub base_url: String,
    /// `-config`: path to the JSON config file.
    pub config_path: String,
    /// `-data-dir`: single-root override for config.json, logs/ and artifacts/.
    pub data_dir: String,
    /// `-session-logs`: write streamed session logs to persistent storage (default `true`).
    pub session_logs: bool,
}

impl Default for CliArgs {
    fn default() -> Self {
        CliArgs {
            bind_ip: "127.0.0.1".to_string(),
            bind_port: 8080,
            display: ":0".to_string(),
            dpi: 72.0,
            fontfile: "internal/config/assets/fonts/JetBrainsMono-Regular.ttf".to_string(),
            hinting: "none".to_string(),
            size: 9.0,
            spacing: 1.5,
            wonb: false,
            provider: String::new(),
            api_key: String::new(),
            model: String::new(),
            base_url: String::new(),
            config_path: String::new(),
            data_dir: String::new(),
            session_logs: true,
        }
    }
}

fn flag_value(
    it: &mut impl Iterator<Item = String>,
    inline: Option<String>,
    name: &str,
) -> Result<String, ConfigError> {
    match inline {
        Some(v) => Ok(v),
        None => it
            .next()
            .ok_or_else(|| ConfigError::MissingValue { name: name.to_string() }),
    }
}

fn bool_value(inline: Option<String>, name: &str) -> Result<bool, ConfigError> {
    match inline {
        None => Ok(true),
        Some(v) => match v.as_str() {
            "1" | "t" | "T" | "TRUE" | "true" | "True" => Ok(true),
            "0" | "f" | "F" | "FALSE" | "false" | "False" => Ok(false),
            _ => Err(ConfigError::InvalidValue {
                name: name.to_string(),
                value: v,
                reason: "expected bool".to_string(),
            }),
        },
    }
}

fn parse_float(name: &str, v: &str) -> Result<f64, ConfigError> {
    v.parse::<f64>().map_err(|e| ConfigError::InvalidValue {
        name: name.to_string(),
        value: v.to_string(),
        reason: e.to_string(),
    })
}

/// Parse command-line arguments with Go `flag`-style syntax (`-ip 1.2.3.4`,
/// `--port=9000`, `-whiteonblack`, `-session-logs=false`). Parsing stops at
/// `--` or the first non-flag argument, which is ignored like Go's
/// `flag.Parse` leaves positionals in `flag.Args()`.
pub fn parse_args<I>(args: I) -> Result<CliArgs, ConfigError>
where
    I: IntoIterator<Item = String>,
{
    let mut out = CliArgs::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg == "--" || arg == "-" || !arg.starts_with('-') {
            break;
        }
        let body = arg.trim_start_matches('-');
        if body.is_empty() {
            break;
        }
        let (name, inline) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (body, None),
        };
        match name {
            "ip" => out.bind_ip = flag_value(&mut it, inline, name)?,
            "port" => {
                let v = flag_value(&mut it, inline, name)?;
                out.bind_port = v.parse::<u16>().map_err(|e| ConfigError::InvalidValue {
                    name: name.to_string(),
                    value: v.clone(),
                    reason: e.to_string(),
                })?;
            }
            "display" => out.display = flag_value(&mut it, inline, name)?,
            "dpi" => {
                let v = flag_value(&mut it, inline, name)?;
                out.dpi = parse_float(name, &v)?;
            }
            "fontfile" => out.fontfile = flag_value(&mut it, inline, name)?,
            "hinting" => out.hinting = flag_value(&mut it, inline, name)?,
            "size" => {
                let v = flag_value(&mut it, inline, name)?;
                out.size = parse_float(name, &v)?;
            }
            "spacing" => {
                let v = flag_value(&mut it, inline, name)?;
                out.spacing = parse_float(name, &v)?;
            }
            "whiteonblack" => out.wonb = bool_value(inline, name)?,
            "provider" => out.provider = flag_value(&mut it, inline, name)?,
            "key" => out.api_key = flag_value(&mut it, inline, name)?,
            "model" => out.model = flag_value(&mut it, inline, name)?,
            "base-url" => out.base_url = flag_value(&mut it, inline, name)?,
            "config" => out.config_path = flag_value(&mut it, inline, name)?,
            "data-dir" => out.data_dir = flag_value(&mut it, inline, name)?,
            "session-logs" => out.session_logs = bool_value(inline, name)?,
            _ => return Err(ConfigError::UnknownFlag(name.to_string())),
        }
    }
    Ok(out)
}

/// The resolved runtime configuration (the Go package's `runtimeConfig`).
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub default_provider: String,
    pub default_model: String,
    pub logging_enabled: bool,
    pub logs_dir: String,
    pub artifacts_dir: String,
    pub data_dir: String,
    pub cache_dir: String,
    pub config_dir: String,
    pub state_dir: String,
    pub config_path: String,
    pub providers: BTreeMap<String, ProviderCredentials>,
    pub provider_order: Vec<String>,
    /// The system (pre-account) XDG roots: the active account's directories
    /// are `users/<hash>` under these.
    pub base_config_dir: String,
    pub base_data_dir: String,
    pub base_state_dir: String,
    pub base_cache_dir: String,
    pub telegram: TelegramConfig,
    /// The bot token as it stands in the config file (before the
    /// `TELEGRAM_BOT_TOKEN` env override): what gets written back on save.
    pub telegram_file_token: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            default_provider: String::new(),
            default_model: String::new(),
            logging_enabled: true,
            logs_dir: String::new(),
            artifacts_dir: String::new(),
            data_dir: String::new(),
            cache_dir: String::new(),
            config_dir: String::new(),
            state_dir: String::new(),
            config_path: String::new(),
            providers: BTreeMap::new(),
            provider_order: default_provider_order(),
            base_config_dir: String::new(),
            base_data_dir: String::new(),
            base_state_dir: String::new(),
            base_cache_dir: String::new(),
            telegram: TelegramConfig::default(),
            telegram_file_token: String::new(),
        }
    }
}

impl Config {
    /// Load the optional JSON config file and merge CLI arguments, using the
    /// process environment for the XDG variables, `DATA_DIR`, `CONFIG_PATH`
    /// and `HOME`.
    ///
    /// Port of Go's `LoadConfig`: resolves the directories, creates them and a
    /// starter `config.json` when missing, reads the config file and applies
    /// the CLI overrides.
    pub fn load(args: &CliArgs) -> Result<Config, ConfigError> {
        let mut cfg = Config { providers: default_provider_catalog(), ..Config::default() };

        // Directories follow the XDG Base Directory specification:
        //   config : $XDG_CONFIG_HOME/thunderhead/config.json   (default ~/.config/thunderhead)
        //   data   : $XDG_DATA_HOME/thunderhead                 (default ~/.local/share/thunderhead)
        //            SQLite databases, concept-space data, artifacts, models, samples
        //   state  : $XDG_STATE_HOME/thunderhead/logs           (default ~/.local/state/thunderhead)
        //            session logs, history, state
        //   cache  : $XDG_CACHE_HOME/thunderhead                (default ~/.cache/thunderhead)
        //            regenerable caches
        let (xdg_config, xdg_data, xdg_state, xdg_cache) = xdg_base_dirs();
        // Per-account layout: <root>/users/<hash-of-username>/... for the
        // account that is logged in (empty account = the system roots).
        let account = active_account();
        let sub = if account.is_empty() {
            String::new()
        } else {
            join_paths(&["users", &user_hash(&account)])
        };
        let with_account = |base: &str| {
            if sub.is_empty() {
                base.to_string()
            } else {
                join_paths(&[base, &sub])
            }
        };
        let mut config_dir = with_account(&xdg_config);
        let data_home_dir = with_account(&xdg_data);
        let mut state_dir = with_account(&xdg_state);
        let mut cache_dir = with_account(&xdg_cache);

        let mut data_dir = data_home_dir.clone();
        let mut logs_dir = join_paths(&[&state_dir, "logs"]);
        let mut artifacts_dir = join_paths(&[&data_home_dir, "artifacts"]);
        let mut default_cfg_path = join_paths(&[&config_dir, "config.json"]);
        // The roots the per-account directories hang under (the migration of
        // a pre-account installation reads them).
        let mut base_config_dir = xdg_config.clone();
        let mut base_data_dir = xdg_data.clone();
        let mut base_state_dir = xdg_state.clone();
        let mut base_cache_dir = xdg_cache.clone();

        // An explicit single root (-data-dir / DATA_DIR) keeps config.json,
        // logs/ and artifacts/ under that one directory (tests, custom
        // deployments); an account's directories hang under it too.
        let explicit_data_dir = {
            let from_arg = args.data_dir.trim();
            if !from_arg.is_empty() {
                Some(expand_home(&args.data_dir))
            } else {
                env_trimmed("DATA_DIR").map(|d| expand_home(&d))
            }
        };
        let has_explicit_data_dir = explicit_data_dir.is_some();
        if let Some(dir) = explicit_data_dir {
            base_config_dir = dir.clone();
            base_data_dir = dir.clone();
            base_state_dir = dir.clone();
            base_cache_dir = dir.clone();
            data_dir = with_account(&dir);
            logs_dir = join_paths(&[&data_dir, "logs"]);
            artifacts_dir = join_paths(&[&data_dir, "artifacts"]);
            default_cfg_path = join_paths(&[&data_dir, "config.json"]);
            // Every XDG directory follows the single root too: nothing may
            // point at (or create files in) the user's real ~/.config,
            // ~/.local/state or ~/.cache when an explicit root is given.
            config_dir = with_account(&dir);
            state_dir = with_account(&dir);
            cache_dir = with_account(&dir);
        }
        cfg.data_dir = data_dir.clone();
        cfg.logs_dir = logs_dir.clone();
        cfg.artifacts_dir = artifacts_dir.clone();
        cfg.cache_dir = cache_dir.clone();
        cfg.config_dir = config_dir;
        cfg.state_dir = state_dir;
        cfg.base_config_dir = base_config_dir;
        cfg.base_data_dir = base_data_dir;
        cfg.base_state_dir = base_state_dir;
        cfg.base_cache_dir = base_cache_dir;
        cfg.logging_enabled = args.session_logs;

        // Determine config file path. The config is per account
        // (`users/<hash>/config.json`, created when an account is activated
        // at login): with no active account there is no config file — the
        // defaults, the environment and the CLI flags apply until a login
        // activates one. A legacy pre-account `config.json` in the base
        // config dir is still adopted by the first account whose password
        // opens it. An explicit path (`-config-path` / `CONFIG_PATH`) or an
        // explicit single root (`-data-dir` / `DATA_DIR`) is used as given.
        let cfg_path = if !args.config_path.is_empty() {
            args.config_path.clone()
        } else {
            match std::env::var("CONFIG_PATH") {
                Ok(v) if !v.is_empty() => v,
                _ if account.is_empty() && !has_explicit_data_dir => String::new(),
                _ => default_cfg_path.clone(),
            }
        };

        // Whether the config file exists before bootstrap writes a fresh
        // starter: a missing file with backups on disk is a deletion (fall
        // back to the backups), not a fresh installation.
        let main_existed = !cfg_path.is_empty() && std::path::Path::new(&cfg_path).exists();
        bootstrap_data_dir(
            &data_dir,
            &cfg.logs_dir,
            &cfg.artifacts_dir,
            &cache_dir,
            &cfg_path,
            &default_cfg_path,
        );
        cfg.config_path = cfg_path.clone();

        // The Telegram bot config: a token saved in config.json (the
        // settings UI) is used; `TELEGRAM_BOT_TOKEN` from the environment is
        // the fallback when the file has none. The bot is enabled when
        // `telegram.enabled` says so; when the key is absent it runs once a
        // token is configured.
        let mut telegram_enabled: Option<bool> = None;
        let mut telegram_token = String::new();
        let mut telegram_allowed_user_ids: Vec<i64> = Vec::new();
        let mut telegram_user_id = String::new();
        let mut telegram_file_token = String::new();

        // Load optional config file if present. A damaged main file falls
        // back to the mirror copy in the data directory and the previous
        // generation (`config.json.prev`); the main file is healed from
        // whichever copy was readable.
        if !cfg_path.is_empty() {
            match load_config_bytes(&cfg_path, &cfg.data_dir, main_existed) {
                Err(e) => return Err(e),
                Ok(None) => {
                    eprintln!(
                        "Config file {cfg_path} not found; continuing with defaults/CLI flags"
                    );
                }
                Ok(Some((LoadedConfigFile::Encrypted(_), _))) => {
                    // Encrypted at rest with the account password: the
                    // values are read when a login unlocks it
                    // (`unlock_config`); until then the defaults (no API
                    // keys) and the env overrides apply.
                    CONFIG_LOCKED.store(true, Ordering::SeqCst);
                    eprintln!(
                        "Config file {cfg_path} is encrypted: it unlocks at the first UI login"
                    );
                }
                Ok(Some((LoadedConfigFile::Plain(fc), _))) => {
                    eprintln!("Loaded config file: {cfg_path}");
                    apply_file_config_values(&mut cfg, &fc);
                    telegram_enabled = fc.telegram.enabled;
                    telegram_token = fc.telegram.token.trim().to_string();
                    telegram_allowed_user_ids = fc.telegram.allowed_user_ids.clone();
                    telegram_user_id = fc.telegram.user_id.clone();
                    telegram_file_token = fc.telegram.token.trim().to_string();
                }
            }
        }

        // A token saved from the settings (config.json) wins; the
        // `TELEGRAM_BOT_TOKEN` environment variable is used when the file has
        // none (a deployment that passes its token in the environment only).
        if telegram_token.is_empty()
            && let Some(env_token) = env_trimmed("TELEGRAM_BOT_TOKEN")
        {
            telegram_token = env_token;
        }
        let telegram_enabled = telegram_enabled.unwrap_or(!telegram_token.is_empty());
        cfg.telegram = TelegramConfig {
            enabled: telegram_enabled,
            token: telegram_token,
            allowed_user_ids: telegram_allowed_user_ids,
            user_id: telegram_user_id,
        };
        cfg.telegram_file_token = telegram_file_token;

        // Merge CLI flags (CLI args take precedence for the specified provider)
        let mut cli_provider = args.provider.clone();
        if cli_provider.is_empty()
            && (!args.api_key.is_empty() || !args.model.is_empty() || !args.base_url.is_empty())
        {
            cli_provider = "deepseek".to_string();
        }
        if !cli_provider.is_empty() {
            if !cfg.providers.contains_key(&cli_provider) {
                cfg.provider_order.push(cli_provider.clone());
            }
            let mut existing = cfg.providers.get(&cli_provider).cloned().unwrap_or_default();
            if !args.api_key.is_empty() {
                existing.api_key = args.api_key.clone();
            }
            if !args.base_url.is_empty() {
                existing.base_url = args.base_url.clone();
            }
            if !args.model.is_empty() {
                if !existing.models.iter().any(|m| m == &args.model) {
                    existing.models.insert(0, args.model.clone());
                }
                cfg.default_model = args.model.clone();
            }
            cfg.providers.insert(cli_provider.clone(), existing);
            cfg.default_provider = cli_provider;
        }

        // Pick sensible default provider/model if still unset
        if cfg.default_provider.is_empty() {
            for name in &cfg.provider_order {
                if cfg
                    .providers
                    .get(name)
                    .map(|p| !p.api_key.is_empty())
                    .unwrap_or(false)
                {
                    cfg.default_provider = name.clone();
                    break;
                }
            }
            if cfg.default_provider.is_empty() {
                cfg.default_provider = "deepseek".to_string();
            }
        }

        if cfg.default_model.is_empty()
            && let Some(p) = cfg.providers.get(&cfg.default_provider)
            && let Some(first) = p.models.first()
        {
            cfg.default_model = first.clone();
        }

        Ok(cfg)
    }

    /// The current default LLM configuration.
    pub fn llm_config(&self) -> LLMConfig {
        let p = self.providers.get(&self.default_provider).cloned().unwrap_or_default();
        LLMConfig {
            provider: self.default_provider.clone(),
            api_key: p.api_key,
            model: self.default_model.clone(),
            base_url: p.base_url,
        }
    }

    /// Credentials/config for a specific provider.
    pub fn provider_config(&self, provider: &str) -> Option<ProviderCredentials> {
        self.providers.get(provider).cloned()
    }

    /// Find the provider name for a given model ID.
    pub fn resolve_provider_for_model(&self, model: &str) -> Option<String> {
        for name in &self.provider_order {
            if let Some(p) = self.providers.get(name)
                && p.models.iter().any(|m| m == model)
            {
                return Some(name.clone());
            }
        }
        None
    }

    /// The default provider and model.
    pub fn default_provider_and_model(&self) -> (String, String) {
        (self.default_provider.clone(), self.default_model.clone())
    }

    /// All known models with their credential status, models that have
    /// credentials listed first.
    pub fn available_models(&self) -> Vec<ModelInfo> {
        let mut with_creds: Vec<ModelInfo> = Vec::new();
        let mut without_creds: Vec<ModelInfo> = Vec::new();
        for name in &self.provider_order {
            let Some(p) = self.providers.get(name) else {
                continue;
            };
            let has_creds = !p.api_key.is_empty();
            for m in &p.models {
                let levels = thinking_levels_for_model(m);
                let default_level = levels.as_ref().map(|l| l[0].clone()).unwrap_or_default();
                let info = ModelInfo {
                    id: m.clone(),
                    provider: name.clone(),
                    has_credentials: has_creds,
                    free: is_free_model(&p.free_models, m),
                    thinking_levels: levels,
                    default_thinking_level: default_level,
                };
                if has_creds {
                    with_creds.push(info);
                } else {
                    without_creds.push(info);
                }
            }
        }
        with_creds.append(&mut without_creds);
        with_creds
    }
}

/// Merges a provider entry from `config.json` into its built-in catalog entry.
/// The API key and base URL override the catalog. Models and free models are
/// ADDED to the catalog lists (configured models first, then catalog models
/// that are missing) instead of replacing them, so an older `config.json` can
/// never hide models a catalog update added later (for example a new free
/// Gemini model). `config.json` can only extend the list.
pub fn merge_provider_config(
    catalog: &ProviderCredentials,
    cfg: &ProviderCredentials,
) -> ProviderCredentials {
    let mut merged = catalog.clone();
    if !cfg.api_key.is_empty() {
        merged.api_key = cfg.api_key.clone();
    }
    if !cfg.base_url.is_empty() {
        merged.base_url = cfg.base_url.clone();
    }
    if !cfg.models.is_empty() {
        merged.models = union_strings(&cfg.models, &catalog.models);
    }
    if !cfg.free_models.is_empty() {
        merged.free_models = union_strings(&cfg.free_models, &catalog.free_models);
    }
    merged
}

/// The elements of `first` followed by the elements of `extra` that are not
/// already present (exact match, order preserved).
pub fn union_strings(first: &[String], extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(first.len() + extra.len());
    for list in [first, extra] {
        for s in list {
            if !out.iter().any(|e| e == s) {
                out.push(s.clone());
            }
        }
    }
    out
}

/// Reports whether `model` is listed as free for a provider.
pub fn is_free_model(free_models: &[String], model: &str) -> bool {
    let model = model.trim();
    free_models
        .iter()
        .any(|fm| fm.trim().to_lowercase() == model.to_lowercase())
}

/// The provider entries written to a new starter `config.json`: an empty
/// `apiKey` slot for every catalog provider.
pub fn starter_providers() -> BTreeMap<String, ProviderCredentials> {
    default_provider_catalog()
        .into_keys()
        .map(|name| (name, ProviderCredentials::default()))
        .collect()
}

/// Returns `$ENV` when non-empty (trimmed) and absolute, else
/// `<home>/<fallback>`; a relative value is ignored, as the XDG specification
/// requires.
pub fn xdg_home(env: &str, fallback: &str) -> String {
    if let Ok(v) = std::env::var(env) {
        let v = v.trim();
        if !v.is_empty() && v.starts_with('/') {
            return v.to_string();
        }
    }
    if let Some(home) = user_home_dir() {
        return join_paths(&[&home, fallback]);
    }
    fallback.to_string()
}

/// Replaces a leading `~` with the user's home directory.
pub fn expand_home(p: &str) -> String {
    let t = p.trim();
    if (t == "~" || t.starts_with("~/"))
        && let Some(home) = user_home_dir()
    {
        let rest = t.strip_prefix('~').unwrap_or("");
        return join_paths(&[&home, rest.trim_start_matches('/')]);
    }
    p.to_string()
}

fn user_home_dir() -> Option<String> {
    std::env::var("HOME").ok().filter(|h| !h.is_empty())
}

fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Lexical path cleaning matching Go's `filepath.Clean` for Unix paths.
pub fn clean_path(p: &str) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let rooted = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                match parts.last() {
                    Some(&last) if last != ".." => {
                        parts.pop();
                    }
                    Some(_) => {
                        if !rooted {
                            parts.push("..");
                        }
                    }
                    None => {
                        if !rooted {
                            parts.push("..");
                        }
                    }
                }
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Joins path elements like Go's `filepath.Join` (empty elements ignored,
/// result cleaned, all-empty returns "").
pub fn join_paths(parts: &[&str]) -> String {
    let non_empty: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if non_empty.is_empty() {
        return String::new();
    }
    clean_path(&non_empty.join("/"))
}

/// The directory part of a path, matching Go's `filepath.Dir`.
fn parent_dir(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut i = bytes.len() as isize - 1;
    while i >= 0 && bytes[i as usize] != b'/' {
        i -= 1;
    }
    if i < 0 {
        return ".".to_string();
    }
    clean_path(&path[..(i + 1) as usize])
}

fn mkdir_all_755(path: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o755).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

fn create_exclusive_600(path: &str) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Ensures the data directory, logs/, artifacts/, the cache directory, the
/// config directory and a starter `config.json` exist without ever overwriting
/// or destroying existing files.
pub fn bootstrap_data_dir(
    data_dir: &str,
    logs_dir: &str,
    artifacts_dir: &str,
    cache_dir: &str,
    cfg_path: &str,
    default_cfg_path: &str,
) {
    let cfg_dir = if cfg_path.is_empty() { String::new() } else { parent_dir(cfg_path) };
    let mut dirs: Vec<&str> = vec![data_dir, logs_dir, artifacts_dir];
    if !cache_dir.is_empty() {
        dirs.push(cache_dir);
    }
    if !cfg_path.is_empty() && !cfg_dir.is_empty() {
        dirs.push(&cfg_dir);
    }
    for dir in dirs {
        if let Err(e) = mkdir_all_755(dir) {
            eprintln!("Warning: failed to create directory {dir}: {e}");
            return;
        }
    }

    if clean_path(cfg_path) != clean_path(default_cfg_path) {
        return;
    }

    let mut f = match create_exclusive_600(cfg_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return,
        Err(e) => {
            eprintln!("Warning: failed to create starter config {cfg_path}: {e}");
            return;
        }
    };

    let starter = FileConfig {
        default_provider: "deepseek".to_string(),
        default_model: "deepseek-flash".to_string(),
        logging: LoggingConfig { enabled: Some(true), dir: logs_dir.to_string() },
        artifacts: ArtifactsConfig { dir: artifacts_dir.to_string() },
        telegram: FileTelegramConfig::default(),
        // Only an API key slot per provider. Model lists and base URLs are
        // deliberately not written: they come from the built-in catalog, which
        // stays the single source of truth (a copy here would keep pinning old
        // models and hide later catalog updates such as new free models).
        providers: starter_providers(),
    };

    let mut json = String::new();
    match serde_json::to_string_pretty(&starter) {
        Ok(s) => {
            let _ = writeln!(json, "{s}");
        }
        Err(e) => {
            eprintln!("Warning: failed to write starter config {cfg_path}: {e}");
            return;
        }
    }
    if let Err(e) = std::io::Write::write_all(&mut f, json.as_bytes()) {
        eprintln!("Warning: failed to write starter config {cfg_path}: {e}");
        return;
    }
    eprintln!(
        "Created starter config at {cfg_path} — add your provider API keys there or pass --provider/--key"
    );
}

// ---------------------------------------------------------------------------
// Global state (Go's package-level `rt` + flag variables)
// ---------------------------------------------------------------------------

static STATE: OnceLock<RwLock<Config>> = OnceLock::new();
static CLI: OnceLock<RwLock<CliArgs>> = OnceLock::new();
/// Serialises configuration tests that mutate the process environment/state.
#[cfg(test)]
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn state() -> &'static RwLock<Config> {
    STATE.get_or_init(|| RwLock::new(Config::default()))
}

fn cli() -> &'static RwLock<CliArgs> {
    CLI.get_or_init(|| RwLock::new(CliArgs::default()))
}

fn read_state<T>(f: impl FnOnce(&Config) -> T) -> T {
    let guard = state().read().unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

fn write_state<T>(f: impl FnOnce(&mut Config) -> T) -> T {
    let mut guard = state().write().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

/// Install the CLI args used by [`load_config`] and the CLI setters/getters.
pub fn set_cli_args(args: CliArgs) {
    let mut guard = cli().write().unwrap_or_else(|e| e.into_inner());
    *guard = args;
}

/// A copy of the currently installed CLI args.
pub fn cli_args() -> CliArgs {
    let guard = cli().read().unwrap_or_else(|e| e.into_inner());
    guard.clone()
}

/// Load the config using the installed [`CliArgs`] and publish it globally.
pub fn load_config() -> Result<(), ConfigError> {
    let args = cli_args();
    load_config_with(&args)
}

/// Load the config from `args` and publish it globally.
pub fn load_config_with(args: &CliArgs) -> Result<(), ConfigError> {
    // Remembered: a later `activate_user` reloads the config with the same
    // arguments (the same --data-dir / --config overrides).
    set_cli_args(args.clone());
    let cfg = Config::load(args)?;
    write_state(|s| *s = cfg);
    Ok(())
}

/// Returns whether persistent session log files are enabled.
pub fn is_session_logging_enabled() -> bool {
    read_state(|c| c.logging_enabled)
}

/// The directory for persistent session logs.
pub fn get_logs_dir() -> String {
    read_state(|c| c.logs_dir.clone())
}

/// The persistent data directory.
pub fn get_data_dir() -> String {
    read_state(|c| c.data_dir.clone())
}

/// The resolved path of the JSON config file ("" if none).
pub fn get_config_path() -> String {
    read_state(|c| c.config_path.clone())
}

/// The directory for persistent task artifacts.
pub fn get_artifacts_dir() -> String {
    read_state(|c| c.artifacts_dir.clone())
}

/// The directory for regenerable caches (`$XDG_CACHE_HOME/thunderhead`).
pub fn get_cache_dir() -> String {
    read_state(|c| c.cache_dir.clone())
}

/// The configuration directory (`$XDG_CONFIG_HOME/thunderhead`).
pub fn get_config_dir() -> String {
    read_state(|c| c.config_dir.clone())
}

/// The state directory (`$XDG_STATE_HOME/thunderhead`).
pub fn get_state_dir() -> String {
    read_state(|c| c.state_dir.clone())
}

/// The current default LLM configuration.
pub fn get_llm_config() -> LLMConfig {
    read_state(|c| c.llm_config())
}

/// Credentials/config for a specific provider.
pub fn get_provider_config(provider: &str) -> Option<ProviderCredentials> {
    read_state(|c| c.provider_config(provider))
}

/// Find the provider name for a given model ID.
pub fn resolve_provider_for_model(model: &str) -> Option<String> {
    read_state(|c| c.resolve_provider_for_model(model))
}

/// The default provider and model.
pub fn get_default_provider_and_model() -> (String, String) {
    read_state(|c| c.default_provider_and_model())
}

/// All known models with their credential status, models that have
/// credentials listed first.
pub fn get_available_models() -> Vec<ModelInfo> {
    read_state(|c| c.available_models())
}

/// The resolved private Telegram bot configuration (`telegram` in
/// `config.json`, token optionally overridden by `TELEGRAM_BOT_TOKEN`).
pub fn get_telegram_config() -> TelegramConfig {
    read_state(|c| c.telegram.clone())
}

// ---------------------------------------------------------------------------
// config.json at rest: encrypted with the account password
// ---------------------------------------------------------------------------
//
// The config file holds API keys and the Telegram bot token: it is written
// encrypted with a key derived from the Thunderhead account password
// (PBKDF2-HMAC-SHA256 over a random salt, then AES-256-GCM):
//
//   { "thunderheadConfig": { "version": 1, "kdf": "pbkdf2-hmac-sha256",
//       "iterations": 210000, "salt": "<hex>", "nonce": "<hex>",
//       "ciphertext": "<hex>" } }
//
// The key is derived when a user logs in (`unlock_config(password)`); the
// running backend keeps the derived key in memory and every save re-encrypts
// with it. Before any password exists (fresh install) the file is written
// plain: the first registration encrypts it. A process restart leaves the
// config locked until the first login; the env / CLI overrides always apply.

const KDF_ITERATIONS: u32 = 210_000;
const ENVELOPE_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ConfigEnvelope {
    version: u32,
    kdf: String,
    iterations: u32,
    /// Hex-encoded 16-byte salt.
    salt: String,
    /// Hex-encoded 12-byte nonce.
    nonce: String,
    /// Hex-encoded ciphertext (includes the 16-byte GCM tag).
    ciphertext: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct EncryptedConfigFile {
    #[serde(rename = "thunderheadConfig")]
    thunderhead_config: ConfigEnvelope,
}

/// The derived key (and the salt it was derived with: reused on save so the
/// key stays valid).
#[derive(Clone)]
struct ConfigCrypto {
    key: [u8; 32],
    salt: [u8; 16],
    iterations: u32,
}

static CONFIG_CRYPTO: OnceLock<RwLock<Option<ConfigCrypto>>> = OnceLock::new();
static CONFIG_LOCKED: AtomicBool = AtomicBool::new(false);

fn crypto_slot() -> &'static RwLock<Option<ConfigCrypto>> {
    CONFIG_CRYPTO.get_or_init(|| RwLock::new(None))
}

/// Whether the config file is encrypted and has not been unlocked yet (no
/// login since the process started).
pub fn config_locked() -> bool {
    CONFIG_LOCKED.load(Ordering::SeqCst)
}

/// Whether the loaded config file was encrypted at rest (an encrypted
/// envelope, possibly inside the erasure-coded container).
pub fn is_config_file_encrypted(data: &[u8]) -> bool {
    matches!(parse_config_file(data), Some(LoadedConfigFile::Encrypted(_)))
}

/// What a config file holds, parsed without the password.
enum LoadedConfigFile {
    /// An encrypted envelope (possibly read out of a repaired container).
    Encrypted(EncryptedConfigFile),
    /// A plaintext FileConfig (a fresh installation, before the first login).
    Plain(FileConfig),
}

/// The JSON envelope bytes of a config file: the Reed–Solomon container
/// payload when the file is a container, the bytes themselves otherwise.
fn config_envelope_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    if container::looks_like_container(data) {
        container::decode(data)
    } else {
        Ok(data.to_vec())
    }
}

/// Parses a config file without the password: a container (rebuilt from its
/// parity blocks when up to 6 blocks are lost), a legacy JSON envelope or a
/// plaintext `FileConfig`.
fn parse_config_file(data: &[u8]) -> Option<LoadedConfigFile> {
    let payload = config_envelope_bytes(data).ok()?;
    if let Ok(enc) = serde_json::from_slice::<EncryptedConfigFile>(&payload) {
        return Some(LoadedConfigFile::Encrypted(enc));
    }
    serde_json::from_slice::<FileConfig>(&payload).ok().map(LoadedConfigFile::Plain)
}

/// The mirror copy of the config in the data directory: a second location
/// (different directory, different inode) written on every encrypted save.
fn mirror_config_path(data_dir: &str) -> Option<String> {
    if data_dir.is_empty() { None } else { Some(join_paths(&[data_dir, "config.mirror"])) }
}

/// The config copies in fallback order: the main file, the mirror copy in the
/// data directory (written with every save, so the freshest copy) and the
/// previous generation (`config.json.prev`).
fn config_candidates(path: &str, data_dir: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    if let Some(mirror) = mirror_config_path(data_dir) {
        out.push(mirror);
    }
    out.push(format!("{path}.prev"));
    out
}

/// Writes `bytes` to `path` atomically (temp file + rename, mode 0600).
fn write_config_bytes(path: &str, bytes: &[u8]) -> Result<(), ConfigError> {
    if let Some(dir) = std::path::Path::new(path).parent()
        && !dir.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| ConfigError::ReadConfigFile {
        path: tmp.clone(),
        source: e,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| ConfigError::ReadConfigFile { path: path.to_string(), source: e })?;
    Ok(())
}

/// Rewrites `path` with the canonical container encoding when `data` was a
/// container whose bytes differ (blocks rebuilt from parity, a repaired
/// header or CRC-table copy), so the repair lands on disk as well.
fn heal_container_bytes(path: &str, data: &[u8]) {
    if !container::looks_like_container(data) {
        return;
    }
    let Ok(payload) = container::decode(data) else { return };
    let Ok(canonical) = container::encode(&payload) else { return };
    if canonical != data {
        let _ = write_config_bytes(path, &canonical);
    }
}

/// Reads the config through the fallback chain (`path`, mirror, `path.prev`):
/// the first copy that parses wins; when a backup was needed the main file is
/// rewritten from it (healing). `None` when no config exists at all; a main
/// file that exists but has no readable copy returns `ParseConfigFile`.
fn load_config_bytes(
    path: &str,
    data_dir: &str,
    main_existed: bool,
) -> Result<Option<(LoadedConfigFile, String)>, ConfigError> {
    let candidates = config_candidates(path, data_dir);
    let mut main_parse_err: Option<serde_json::Error> = None;
    // A starter config bootstrap wrote over a missing file: used only when no
    // backup on disk exists (the file was deleted, not a fresh install).
    let mut fresh_plain: Option<(String, Vec<u8>, LoadedConfigFile)> = None;
    for (i, cand) in candidates.iter().enumerate() {
        let data = match std::fs::read(cand) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                if i == 0 {
                    return Err(ConfigError::ReadConfigFile { path: path.to_string(), source: e });
                }
                eprintln!("Warning: failed to read config backup {cand}: {e}");
                continue;
            }
        };
        match parse_config_file(&data) {
            Some(LoadedConfigFile::Encrypted(enc)) => {
                if i > 0 {
                    eprintln!("Config file {path} was unreadable; restored from {cand}");
                    let _ = write_config_bytes(path, &data);
                }
                heal_container_bytes(path, &data);
                return Ok(Some((LoadedConfigFile::Encrypted(enc), cand.clone())));
            }
            Some(LoadedConfigFile::Plain(fc)) => {
                if i == 0 && main_existed {
                    // A plaintext main file that was there before boot: a
                    // fresh installation waiting for its first login.
                    return Ok(Some((LoadedConfigFile::Plain(fc), cand.clone())));
                }
                if fresh_plain.is_none() {
                    fresh_plain = Some((cand.clone(), data, LoadedConfigFile::Plain(fc)));
                }
            }
            None => {
                if i == 0 {
                    let payload = config_envelope_bytes(&data).unwrap_or(data);
                    main_parse_err = serde_json::from_slice::<FileConfig>(&payload).err();
                }
            }
        }
    }
    if let Some((source, data, parsed)) = fresh_plain {
        if source != candidates[0] {
            eprintln!("Config file {path} was missing; restored from {source}");
            let _ = write_config_bytes(path, &data);
        }
        return Ok(Some((parsed, source)));
    }
    if let Some(source) = main_parse_err {
        return Err(ConfigError::ParseConfigFile { path: path.to_string(), source });
    }
    Ok(None)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    let digit = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    for pair in bytes.chunks_exact(2) {
        out.push((digit(pair[0])? << 4) | digit(pair[1])?);
    }
    Some(out)
}

fn random_bytes(n: usize) -> Result<Vec<u8>, ConfigError> {
    use ring::rand::SecureRandom;
    let rng = ring::rand::SystemRandom::new();
    let mut out = vec![0u8; n];
    rng.fill(&mut out)
        .map_err(|_| ConfigError::ConfigCrypto("system random unavailable".to_string()))?;
    Ok(out)
}

fn derive_key(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    let iterations = iterations.max(1_000);
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(iterations).expect("non-zero iterations"),
        salt,
        password.as_bytes(),
        &mut key,
    );
    key
}

fn encrypt_file_config(fc: &FileConfig, crypto: &ConfigCrypto) -> Result<Vec<u8>, ConfigError> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    let mut plain = serde_json::to_vec_pretty(fc)
        .map_err(|e| ConfigError::ConfigCrypto(format!("serialise config: {e}")))?;
    let nonce_bytes: [u8; 12] = random_bytes(12)?
        .try_into()
        .map_err(|_| ConfigError::ConfigCrypto("bad nonce length".to_string()))?;
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &crypto.key)
            .map_err(|_| ConfigError::ConfigCrypto("bad key".to_string()))?,
    );
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::empty(),
        &mut plain,
    )
    .map_err(|_| ConfigError::ConfigCrypto("seal failed".to_string()))?;
    let env = ConfigEnvelope {
        version: ENVELOPE_VERSION,
        kdf: "pbkdf2-hmac-sha256".to_string(),
        iterations: crypto.iterations,
        salt: hex_encode(&crypto.salt),
        nonce: hex_encode(&nonce_bytes),
        ciphertext: hex_encode(&plain),
    };
    serde_json::to_vec_pretty(&EncryptedConfigFile { thunderhead_config: env })
        .map_err(|e| ConfigError::ConfigCrypto(format!("serialise envelope: {e}")))
}

fn decrypt_file_config(data: &[u8], password: &str) -> Result<(FileConfig, ConfigCrypto), ConfigError> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    let payload =
        config_envelope_bytes(data).map_err(ConfigError::ConfigCrypto)?;
    let enc: EncryptedConfigFile = serde_json::from_slice(&payload)
        .map_err(|e| ConfigError::ConfigCrypto(format!("parse envelope: {e}")))?;
    let env = enc.thunderhead_config;
    if env.kdf != "pbkdf2-hmac-sha256" {
        return Err(ConfigError::ConfigCrypto(format!("unsupported kdf {:?}", env.kdf)));
    }
    let salt = hex_decode(&env.salt).ok_or_else(|| ConfigError::ConfigCrypto("bad salt".to_string()))?;
    let nonce_vec =
        hex_decode(&env.nonce).ok_or_else(|| ConfigError::ConfigCrypto("bad nonce".to_string()))?;
    let nonce_bytes: [u8; 12] =
        nonce_vec.try_into().map_err(|_| ConfigError::ConfigCrypto("bad nonce length".to_string()))?;
    let mut ct =
        hex_decode(&env.ciphertext).ok_or_else(|| ConfigError::ConfigCrypto("bad ciphertext".to_string()))?;
    let key_bytes = derive_key(password, &salt, env.iterations);
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &key_bytes)
            .map_err(|_| ConfigError::ConfigCrypto("bad key".to_string()))?,
    );
    let plain = key
        .open_in_place(Nonce::assume_unique_for_key(nonce_bytes), Aad::empty(), &mut ct)
        .map_err(|_| ConfigError::ConfigCrypto("wrong password or corrupted config".to_string()))?;
    let fc: FileConfig = serde_json::from_slice(plain)
        .map_err(|e| ConfigError::ConfigCrypto(format!("parse config: {e}")))?;
    let salt_arr: [u8; 16] =
        salt.try_into().map_err(|_| ConfigError::ConfigCrypto("bad salt length".to_string()))?;
    Ok((
        fc,
        ConfigCrypto { key: key_bytes, salt: salt_arr, iterations: env.iterations },
    ))
}

/// Merges the file's provider / default / logging / artifact values into `cfg`
/// (the shared part of [`Config::load`] and [`unlock_config`]).
fn apply_file_config_values(cfg: &mut Config, fc: &FileConfig) {
    if !fc.default_provider.is_empty() {
        cfg.default_provider = fc.default_provider.clone();
    }
    if !fc.default_model.is_empty() {
        cfg.default_model = fc.default_model.clone();
    }
    if let Some(enabled) = fc.logging.enabled {
        cfg.logging_enabled = enabled;
    }
    if !fc.logging.dir.is_empty() {
        cfg.logs_dir = expand_home(&fc.logging.dir);
    }
    if !fc.artifacts.dir.is_empty() {
        cfg.artifacts_dir = expand_home(&fc.artifacts.dir);
    }
    for (name, pcfg) in &fc.providers {
        let existing = cfg.providers.get(name).cloned().unwrap_or_default();
        if !cfg.providers.contains_key(name) {
            cfg.provider_order.push(name.clone());
        }
        cfg.providers.insert(name.clone(), merge_provider_config(&existing, pcfg));
    }
    // A default provider/model that the file leaves out but a key now covers.
    if cfg.default_provider.is_empty() {
        for name in &cfg.provider_order {
            if cfg.providers.get(name).map(|p| !p.api_key.is_empty()).unwrap_or(false) {
                cfg.default_provider = name.clone();
                break;
            }
        }
    }
    if cfg.default_model.is_empty()
        && let Some(p) = cfg.providers.get(&cfg.default_provider)
        && let Some(first) = p.models.first()
    {
        cfg.default_model = first.clone();
    }
}

/// Adopts the pre-account (global) `config.json` into the account `sub`: the
/// file is moved only when it is plaintext (the `unlock_config` that follows
/// encrypts it) or when it decrypts with `password` — an encrypted config
/// another account's password does not open is left where it is for its owner.
fn adopt_legacy_into(sub: &str, password: &str) {
    if sub.is_empty() {
        return;
    }
    let bcfg = read_state(|c| c.base_config_dir.clone());
    if bcfg.is_empty() {
        return;
    }
    let legacy = join_paths(&[&bcfg, "config.json"]);
    let target = join_paths(&[&bcfg, sub, "config.json"]);
    if std::path::Path::new(&target).exists() || !std::path::Path::new(&legacy).exists() {
        return;
    }
    let data = match std::fs::read(&legacy) {
        Ok(d) => d,
        Err(_) => return,
    };
    match parse_config_file(&data) {
        Some(LoadedConfigFile::Encrypted(_)) => {
            if decrypt_file_config(&data, password).is_err() {
                return; // not this account's config
            }
        }
        Some(LoadedConfigFile::Plain(_)) => {}
        None => return,
    }
    if let Some(dir) = std::path::Path::new(&target).parent() {
        let _ = mkdir_all_755(&dir.to_string_lossy());
    }
    match std::fs::rename(&legacy, &target) {
        Ok(()) => eprintln!("Adopted the pre-account config into {target}"),
        Err(e) => eprintln!("adopt config {legacy} -> {target}: {e}"),
    }
}

/// Moves the pre-account (global) runtime data into the account's own
/// directories the first time that account is activated: the concept-space
/// database / samples, artifacts, models, the session logs and the Telegram
/// owner file. `config.json` is adopted by [`adopt_legacy_config`] (it needs
/// the password). The shared accounts database (`thunderhead.db`) stays in
/// the base data directory — it holds the accounts themselves.
fn migrate_legacy_into(sub: &str) {
    let (bcfg, bdata, bstate) = read_state(|c| {
        (
            c.base_config_dir.clone(),
            c.base_data_dir.clone(),
            c.base_state_dir.clone(),
        )
    });
    if bcfg.is_empty() && bdata.is_empty() {
        return;
    }
    let exists = |p: &str| std::path::Path::new(p).exists();
    let mut moved_any = false;
    for (base, names) in [
        (
            bdata.as_str(),
            &[
                "concept-space.db",
                "concept-space.db-wal",
                "concept-space.db-shm",
                "concept-space",
                "artifacts",
                "models",
            ][..],
        ),
        (bstate.as_str(), &["logs", "telegram-owner"][..]),
    ] {
        for name in names {
            let from = join_paths(&[base, name]);
            let to = join_paths(&[base, sub, name]);
            if !exists(&from) || exists(&to) {
                continue;
            }
            if let Some(parent) = std::path::Path::new(&to).parent() {
                let _ = mkdir_all_755(&parent.to_string_lossy());
            }
            match std::fs::rename(&from, &to) {
                Ok(()) => moved_any = true,
                Err(e) => eprintln!("migrate {from} -> {to}: {e}"),
            }
        }
    }
    if moved_any {
        eprintln!("Moved the pre-account config and data into {sub}");
    }
}

/// Switches the active account: the XDG roots become `<root>/users/<hash>`
/// (see [`user_hash`]) and the account's own `config.json` is loaded (the
/// first activation moves any pre-account config/data into it). Clearing the
/// crypto state: the caller unlocks the account's config with its password.
/// Returns whether the active account changed.
pub fn activate_user(username: &str) -> Result<bool, ConfigError> {
    activate_user_with_password(username, None)
}

/// [`activate_user`] with the account's login password: the pre-account
/// (global) `config.json` is adopted into this account when the password
/// opens it (or the file is plaintext).
pub fn activate_user_with_password(
    username: &str,
    password: Option<&str>,
) -> Result<bool, ConfigError> {
    let username = username.trim().to_string();
    if active_account() == username {
        return Ok(false);
    }
    let sub = if username.is_empty() {
        String::new()
    } else {
        join_paths(&["users", &user_hash(&username)])
    };
    if !username.is_empty() {
        migrate_legacy_into(&sub);
        if let Some(pw) = password {
            adopt_legacy_into(&sub, pw);
        }
    }
    *account_slot().write().unwrap_or_else(|e| e.into_inner()) = username;
    *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
    CONFIG_LOCKED.store(false, Ordering::SeqCst);
    load_config_with(&cli_args())?;
    Ok(true)
}

/// Unlocks an encrypted config file with the account password (called on a
/// successful login / registration). A plaintext file (a fresh install) is
/// adopted AND encrypted with this password. Returns whether anything was
/// unlocked / encrypted.
pub fn unlock_config(password: &str) -> Result<bool, ConfigError> {
    let (path, data_dir) = read_state(|c| (c.config_path.clone(), c.data_dir.clone()));
    if path.is_empty() {
        return Ok(false);
    }
    let candidates = config_candidates(&path, &data_dir);
    let mut main_err: Option<ConfigError> = None;
    let mut saw_plain = false;
    for (i, cand) in candidates.iter().enumerate() {
        let data = match std::fs::read(cand) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                if i == 0 {
                    return Err(ConfigError::ReadConfigFile { path, source: e });
                }
                eprintln!("Warning: failed to read config backup {cand}: {e}");
                continue;
            }
        };
        match parse_config_file(&data) {
            Some(LoadedConfigFile::Encrypted(_)) => match decrypt_file_config(&data, password) {
                Ok((fc, crypto)) => {
                    let was_container = container::looks_like_container(&data);
                    if i > 0 {
                        // A backup opened the config: heal the main file with
                        // the copy that worked.
                        eprintln!("Config file {path} was unreadable; restored from {cand}");
                        let _ = write_config_bytes(&path, &data);
                    }
                    heal_container_bytes(&path, &data);
                    apply_unlocked_config(fc, crypto);
                    if i == 0 && !was_container {
                        // A legacy JSON envelope: rewrite it into the
                        // erasure-coded container (and its mirror) now that
                        // the key is loaded.
                        let _ = save_config();
                    }
                    return Ok(true);
                }
                Err(e) => {
                    if i == 0 {
                        main_err = Some(e);
                    }
                }
            },
            Some(LoadedConfigFile::Plain(_)) => {
                if i == 0 {
                    // A plaintext main file (fresh install): encrypt it with
                    // this password below; never prefer an older backup.
                    saw_plain = true;
                    break;
                }
            }
            None => {
                if i == 0 {
                    let payload = config_envelope_bytes(&data).unwrap_or(data);
                    if let Err(e) = serde_json::from_slice::<FileConfig>(&payload) {
                        main_err = Some(ConfigError::ParseConfigFile {
                            path: path.clone(),
                            source: e,
                        });
                    }
                }
            }
        }
    }
    if let Some(e) = main_err {
        return Err(e);
    }
    if !saw_plain {
        return Ok(false);
    }
    // Plaintext (fresh install): the values are already loaded; encrypt the
    // file with a key derived from this password now.
    let salt_vec = random_bytes(16)?;
    let salt: [u8; 16] = salt_vec
        .try_into()
        .map_err(|_| ConfigError::ConfigCrypto("bad salt length".to_string()))?;
    let key = derive_key(password, &salt, KDF_ITERATIONS);
    *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) =
        Some(ConfigCrypto { key, salt, iterations: KDF_ITERATIONS });
    CONFIG_LOCKED.store(false, Ordering::SeqCst);
    save_config()?;
    Ok(true)
}

/// Applies a decrypted config to the in-memory state and remembers the key.
fn apply_unlocked_config(fc: FileConfig, crypto: ConfigCrypto) {
    write_state(|cfg| {
        apply_file_config_values(cfg, &fc);
        if let Some(enabled) = fc.telegram.enabled {
            cfg.telegram.enabled = enabled;
        }
        cfg.telegram.user_id = fc.telegram.user_id.clone();
        cfg.telegram_file_token = fc.telegram.token.trim().to_string();
        cfg.telegram.allowed_user_ids = fc.telegram.allowed_user_ids.clone();
        let token = if !cfg.telegram_file_token.is_empty() {
            cfg.telegram_file_token.clone()
        } else {
            env_trimmed("TELEGRAM_BOT_TOKEN").unwrap_or_default()
        };
        if fc.telegram.enabled.is_none() {
            cfg.telegram.enabled = !token.is_empty();
        }
        cfg.telegram.token = token;
    });
    *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = Some(crypto);
    CONFIG_LOCKED.store(false, Ordering::SeqCst);
}

fn file_config_from_state() -> FileConfig {
    read_state(|c| {
        let mut telegram = FileTelegramConfig {
            enabled: Some(c.telegram.enabled),
            token: c.telegram_file_token.clone(),
            allowed_user_ids: c.telegram.allowed_user_ids.clone(),
            user_id: c.telegram.user_id.clone(),
        };
        // A token that only exists in the environment is never written.
        if telegram.token.is_empty() && env_trimmed("TELEGRAM_BOT_TOKEN").is_some() {
            telegram.token = c.telegram_file_token.clone();
        }
        FileConfig {
            default_provider: c.default_provider.clone(),
            default_model: c.default_model.clone(),
            logging: LoggingConfig { enabled: Some(c.logging_enabled), dir: String::new() },
            artifacts: ArtifactsConfig::default(),
            telegram,
            providers: c.providers.clone(),
        }
    })
}

/// Whether the Telegram token comes from the environment
/// (`TELEGRAM_BOT_TOKEN`): only when the config file has no token (a token
/// saved from the settings wins).
pub fn telegram_token_from_env() -> bool {
    env_trimmed("TELEGRAM_BOT_TOKEN").is_some() && read_state(|c| c.telegram_file_token.is_empty())
}

/// The Telegram token masked to its last four characters ("" when unset).
pub fn telegram_token_hint() -> String {
    read_state(|c| key_hint(&c.telegram.token))
}

/// The current configuration as plain JSON (the seed config a disposable
/// container gets): built from the in-memory values, never the encrypted file
/// on disk.
pub fn export_plain_config() -> Vec<u8> {
    serde_json::to_vec_pretty(&file_config_from_state()).unwrap_or_default()
}

/// Writes the current configuration to `config.json`: encrypted when a key is
/// loaded (a login happened), plaintext only on a fresh install with no
/// password yet; refuses to write while the encrypted file is still locked.
pub fn save_config() -> Result<(), ConfigError> {
    let (path, data_dir) = read_state(|c| (c.config_path.clone(), c.data_dir.clone()));
    if path.is_empty() {
        return Ok(());
    }
    if CONFIG_LOCKED.load(Ordering::SeqCst) {
        return Err(ConfigError::ConfigLocked);
    }
    let fc = file_config_from_state();
    let (bytes, encrypted) = {
        let guard = crypto_slot().read().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(c) => {
                // The envelope JSON goes into the Reed–Solomon container: the
                // file survives the loss of any 6 of its 512-byte blocks.
                let envelope = encrypt_file_config(&fc, c)?;
                let packed = container::encode(&envelope).map_err(ConfigError::ConfigCrypto)?;
                (packed, true)
            }
            None => (
                serde_json::to_vec_pretty(&fc)
                    .map_err(|e| ConfigError::ConfigCrypto(format!("serialise config: {e}")))?,
                false,
            ),
        }
    };
    if encrypted {
        // Generation chain: the last good encrypted file becomes `.prev`
        // before it is overwritten. A plaintext file is never copied there
        // (it would leak the keys in the clear).
        if let Ok(prev) = std::fs::read(&path)
            && matches!(parse_config_file(&prev), Some(LoadedConfigFile::Encrypted(_)))
        {
            let _ = write_config_bytes(&format!("{path}.prev"), &prev);
        }
    }
    write_config_bytes(&path, &bytes)?;
    if encrypted && let Some(mirror) = mirror_config_path(&data_dir) {
        // The mirror copy lives in the data directory (a different
        // directory/inode than config.json).
        if let Err(e) = write_config_bytes(&mirror, &bytes) {
            eprintln!("Warning: failed to write the mirror config {mirror}: {e}");
        }
    }
    Ok(())
}

/// Sets (or clears, with an empty string) the Telegram bot token and saves the
/// config (encrypted). Enabling follows the token: a token turns the bot on
/// unless `enabled` is given.
pub fn set_telegram_token(token: &str, enabled: Option<bool>) -> Result<(), ConfigError> {
    let token = token.trim().to_string();
    write_state(|c| {
        c.telegram.token = token.clone();
        c.telegram_file_token = token.clone();
        c.telegram.enabled = enabled.unwrap_or(!token.is_empty());
    });
    save_config()
}

/// Turns the Telegram bot on or off (saves the config).
pub fn set_telegram_enabled(on: bool) -> Result<(), ConfigError> {
    write_state(|c| c.telegram.enabled = on);
    save_config()
}

/// Sets the Thunderhead account the Telegram bot acts as (saves the config).
pub fn set_telegram_user_id(user_id: &str) -> Result<(), ConfigError> {
    write_state(|c| c.telegram.user_id = user_id.to_string());
    save_config()
}

/// Sets one provider's API key (empty clears it) and/or base URL and saves.
pub fn set_provider_credentials(
    provider: &str,
    api_key: Option<&str>,
    base_url: Option<&str>,
) -> Result<(), ConfigError> {
    let provider = provider.trim().to_lowercase();
    if provider.is_empty() {
        return Ok(());
    }
    write_state(|c| {
        if !c.providers.contains_key(&provider) {
            c.provider_order.push(provider.clone());
        }
        {
            let entry = c.providers.entry(provider.clone()).or_default();
            if let Some(key) = api_key {
                entry.api_key = key.trim().to_string();
            }
            if let Some(url) = base_url {
                entry.base_url = url.trim().to_string();
            }
        }
        // A provider that just got a key becomes the default when the current
        // default has none.
        if api_key.map(|k| !k.trim().is_empty()).unwrap_or(false) {
            let default_has_key = c
                .providers
                .get(&c.default_provider)
                .map(|p| !p.api_key.is_empty())
                .unwrap_or(false);
            if c.default_provider.is_empty() || !default_has_key {
                c.default_provider = provider.clone();
                if c.default_model.is_empty() {
                    c.default_model = c
                        .providers
                        .get(&provider)
                        .and_then(|p| p.models.first().cloned())
                        .unwrap_or_default();
                }
            }
        }
    });
    save_config()
}

/// Sets the default provider and model (saves the config).
pub fn set_default_provider_model(provider: &str, model: &str) -> Result<(), ConfigError> {
    write_state(|c| {
        if !provider.trim().is_empty() {
            c.default_provider = provider.trim().to_lowercase();
        }
        if !model.trim().is_empty() {
            c.default_model = model.trim().to_string();
        }
    });
    save_config()
}

/// One provider for the settings UI: never the key itself, only whether one
/// is set and its last four characters.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderSummary {
    pub id: String,
    pub name: String,
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(rename = "hasKey")]
    pub has_key: bool,
    #[serde(rename = "keyHint")]
    pub key_hint: String,
    pub models: Vec<String>,
    #[serde(rename = "defaultModel")]
    pub default_model: String,
}

fn key_hint(key: &str) -> String {
    let key = key.trim();
    let n = key.chars().count();
    if n <= 4 {
        return if n == 0 { String::new() } else { "••••".to_string() };
    }
    let tail: String = key.chars().skip(n - 4).collect();
    format!("••••{tail}")
}

/// The provider catalog with key presence (never the key) for the settings UI.
pub fn provider_summaries() -> Vec<ProviderSummary> {
    read_state(|c| {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for name in c.provider_order.iter().chain(c.providers.keys()) {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(p) = c.providers.get(name) else { continue };
            out.push(ProviderSummary {
                id: name.clone(),
                name: provider_display_name(name),
                base_url: p.base_url.clone(),
                has_key: !p.api_key.is_empty(),
                key_hint: key_hint(&p.api_key),
                models: p.models.clone(),
                default_model: p.models.first().cloned().unwrap_or_default(),
            });
        }
        out
    })
}

fn provider_display_name(id: &str) -> String {
    match id {
        "deepseek" => "DeepSeek".to_string(),
        "zai" => "Z.AI (GLM)".to_string(),
        "gemini" => "Google Gemini".to_string(),
        "openai" => "OpenAI".to_string(),
        "anthropic" => "Anthropic".to_string(),
        "qwen" => "Qwen".to_string(),
        "minimax" => "MiniMax".to_string(),
        "groq" => "Groq".to_string(),
        "openrouter" => "OpenRouter".to_string(),
        other => other.to_string(),
    }
}

// --- CLI flag values (Go: dereferencing *config.Display, *config.DPI, ...) ---

/// The configured X11 display (`-display`, default `:0`).
pub fn display() -> String {
    cli_args().display
}

/// Override the X11 display (Go: `*config.Display = ...`).
pub fn set_display(display: &str) {
    let mut guard = cli().write().unwrap_or_else(|e| e.into_inner());
    guard.display = display.to_string();
}

/// The configured server bind IP (`-ip`).
pub fn bind_ip() -> String {
    cli_args().bind_ip
}

/// The configured server port (`-port`).
pub fn bind_port() -> u16 {
    cli_args().bind_port
}

/// The configured DPI (`-dpi`).
pub fn dpi() -> f64 {
    cli_args().dpi
}

/// The configured font file (`-fontfile`).
pub fn fontfile() -> String {
    cli_args().fontfile
}

/// The configured font hinting (`-hinting`).
pub fn hinting() -> String {
    cli_args().hinting
}

/// The configured font size (`-size`).
pub fn size() -> f64 {
    cli_args().size
}

/// The configured line spacing (`-spacing`).
pub fn spacing() -> f64 {
    cli_args().spacing
}

/// The configured white-on-black flag (`-whiteonblack`).
pub fn wonb() -> bool {
    cli_args().wonb
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn install_state(cfg: Config) {
        write_state(|s| *s = cfg);
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "th-config-test-{}-{}-{}-{}",
            std::process::id(),
            tag,
            n,
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Isolated environment for one test: HOME and every XDG base directory
    /// point at a throwaway directory under the system temp dir (/tmp), DATA_DIR
    /// / CONFIG_PATH / TELEGRAM_BOT_TOKEN are cleared, and the process-global
    /// config state (active account, key, lock flag, snapshot) is reset. A test
    /// can therefore never read or write the real ~/.config/thunderhead (or
    /// anything near the user's real files). Drop restores the environment and
    /// removes the directory.
    struct EnvGuard {
        saved: Vec<(String, Option<String>)>,
        root: Option<std::path::PathBuf>,
    }

    impl EnvGuard {
        fn new() -> EnvGuard {
            let mut g = EnvGuard { saved: Vec::new(), root: None };
            let root = temp_dir("env");
            let r = root.to_string_lossy().to_string();
            g.root = Some(root);
            g.set("HOME", &r);
            g.set("XDG_CONFIG_HOME", &join_paths(&[&r, "xdg-config"]));
            g.set("XDG_DATA_HOME", &join_paths(&[&r, "xdg-data"]));
            g.set("XDG_STATE_HOME", &join_paths(&[&r, "xdg-state"]));
            g.set("XDG_CACHE_HOME", &join_paths(&[&r, "xdg-cache"]));
            g.set("DATA_DIR", "");
            g.set("CONFIG_PATH", "");
            g.set("TELEGRAM_BOT_TOKEN", "");
            // No global state may leak in from another test.
            *account_slot().write().unwrap_or_else(|e| e.into_inner()) = String::new();
            *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
            CONFIG_LOCKED.store(false, Ordering::SeqCst);
            write_state(|s| *s = Config::default());
            set_cli_args(CliArgs::default());
            g
        }

        fn set(&mut self, key: &str, value: &str) {
            if !self.saved.iter().any(|(k, _)| k == key) {
                self.saved.push((key.to_string(), std::env::var(key).ok()));
            }
            // SAFETY: all tests that touch the environment hold `TEST_LOCK`.
            unsafe { std::env::set_var(key, value) };
        }

        fn root(&self) -> std::path::PathBuf {
            self.root.clone().expect("isolated root")
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, v) in self.saved.drain(..) {
                unsafe {
                    match v {
                        Some(v) => std::env::set_var(&k, v),
                        None => std::env::remove_var(&k),
                    }
                }
            }
            if let Some(root) = self.root.take() {
                let _ = std::fs::remove_dir_all(&root);
            }
        }
    }

    #[test]
    fn config_file_is_encrypted_at_rest_with_the_password_and_unlocks_with_it() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("crypto");
        let path = dir.join("config.json");
        *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
        CONFIG_LOCKED.store(false, Ordering::SeqCst);
        let mut cfg = Config::default();
        cfg.config_path = path.to_string_lossy().to_string();
        cfg.providers = default_provider_catalog();
        cfg.provider_order = default_provider_order();
        cfg.providers.get_mut("deepseek").unwrap().api_key = "sk-test-secret".into();
        cfg.telegram.token = "123:tok".into();
        cfg.telegram_file_token = "123:tok".into();
        cfg.telegram.enabled = true;
        cfg.telegram.user_id = "usr_1".into();
        install_state(cfg);
        // No password yet (fresh install): the file is plain.
        save_config().unwrap();
        let plain = std::fs::read(&path).unwrap();
        assert!(!is_config_file_encrypted(&plain), "fresh install must write a plain file");
        // The owner's first login adopts the plaintext file and encrypts it.
        assert!(unlock_config("s3cret-pw").unwrap(), "unlock/encrypt a fresh install");
        let enc = std::fs::read(&path).unwrap();
        assert!(is_config_file_encrypted(&enc), "config.json must be encrypted at rest");
        let text = String::from_utf8_lossy(&enc);
        assert!(!text.contains("sk-test-secret"), "an API key is readable in the encrypted file");
        assert!(!text.contains("123:tok"), "the bot token is readable in the encrypted file");
        // A restart: no key in memory, the file is not parsed, then the owner
        // logs in again and it unlocks with the same password.
        *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
        let mut cfg2 = Config::default();
        cfg2.config_path = path.to_string_lossy().to_string();
        cfg2.providers = default_provider_catalog();
        cfg2.provider_order = default_provider_order();
        install_state(cfg2);
        assert!(decrypt_file_config(&enc, "wrong-password").is_err(), "a wrong password must not decrypt");
        assert!(unlock_config("s3cret-pw").unwrap());
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-test-secret");
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-test-secret");
        let tg = get_telegram_config();
        assert_eq!((tg.token.as_str(), tg.user_id.as_str(), tg.enabled), ("123:tok", "usr_1", true));
        // Saving after the unlock stays encrypted.
        set_telegram_enabled(false).unwrap();
        let again = std::fs::read(&path).unwrap();
        assert!(is_config_file_encrypted(&again));
        assert!(!String::from_utf8_lossy(&again).contains("123:tok"));
        assert!(!get_telegram_config().enabled);
        // A locked config refuses to be overwritten with plaintext.
        *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
        CONFIG_LOCKED.store(true, Ordering::SeqCst);
        assert!(save_config().is_err(), "a locked config must not be overwritten");
        CONFIG_LOCKED.store(false, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Encrypts a config with a key in `dir`: `config.json` (container), the
    /// mirror copy in `dir/data` and no plaintext `.prev`.
    fn encrypted_fixture(dir: &std::path::Path) -> (String, String) {
        let path = dir.join("config.json");
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let (p, d) =
            (path.to_string_lossy().to_string(), data_dir.to_string_lossy().to_string());
        *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
        CONFIG_LOCKED.store(false, Ordering::SeqCst);
        let mut cfg = Config::default();
        cfg.config_path = p.clone();
        cfg.data_dir = d.clone();
        cfg.providers = default_provider_catalog();
        cfg.provider_order = default_provider_order();
        cfg.providers.get_mut("deepseek").unwrap().api_key = "sk-resilient".into();
        cfg.telegram.token = "999:tok".into();
        cfg.telegram_file_token = "999:tok".into();
        cfg.telegram.enabled = true;
        cfg.telegram.user_id = "usr-first".into();
        install_state(cfg);
        save_config().unwrap(); // plaintext, before the first login
        unlock_config("s3cret-pw").unwrap(); // encrypts into the container
        (p, d)
    }

    /// Simulates a process restart: no key in memory, fresh default state.
    fn reload_state(config_path: &str, data_dir: &str) {
        *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
        CONFIG_LOCKED.store(false, Ordering::SeqCst);
        let mut cfg = Config::default();
        cfg.config_path = config_path.to_string();
        cfg.data_dir = data_dir.to_string();
        cfg.providers = default_provider_catalog();
        cfg.provider_order = default_provider_order();
        install_state(cfg);
    }

    fn zero_blocks(data: &mut [u8], blocks: &[usize]) {
        for &b in blocks {
            let off = container::BLOCKS_OFFSET + b * container::BLOCK_SIZE;
            for x in &mut data[off..off + container::BLOCK_SIZE] {
                *x = 0;
            }
        }
    }

    #[test]
    fn encrypted_config_is_an_erasure_coded_container_with_a_mirror_and_no_plain_prev() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("container");
        let (path, data_dir) = encrypted_fixture(&dir);
        let main = std::fs::read(&path).unwrap();
        assert_eq!(main.len(), container::CONTAINER_SIZE, "container size");
        assert_eq!(&main[..8], b"THCFG1\0\0", "container magic");
        assert!(is_config_file_encrypted(&main));
        assert!(!String::from_utf8_lossy(&main).contains("sk-resilient"));
        assert!(!String::from_utf8_lossy(&main).contains("999:tok"));
        // The encrypting save must not leave the plaintext starter in `.prev`.
        let prev = format!("{path}.prev");
        assert!(!std::path::Path::new(&prev).exists(), "no plaintext .prev may be written");
        // The mirror copy in the data directory holds the same container.
        let mirror = std::path::Path::new(&data_dir).join("config.mirror");
        assert_eq!(std::fs::read(&mirror).unwrap(), main, "mirror copy is written on every save");
        // A boot with no password sees a locked config (values stay empty).
        *account_slot().write().unwrap_or_else(|e| e.into_inner()) = String::new();
        let mut args = CliArgs::default();
        args.config_path = path.clone();
        args.data_dir = data_dir.clone();
        let cfg = Config::load(&args).unwrap();
        assert!(CONFIG_LOCKED.load(Ordering::SeqCst), "boot must lock an encrypted container");
        assert!(cfg.providers["deepseek"].api_key.is_empty());
        reload_state(&path, &data_dir);
        assert!(unlock_config("s3cret-pw").unwrap());
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-resilient");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn six_corrupted_blocks_in_the_main_container_are_rebuilt_from_parity() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("rsblocks");
        let (path, data_dir) = encrypted_fixture(&dir);
        set_telegram_user_id("usr-second").unwrap();
        // Only the main file is left: no mirror, no prev.
        let mirror = std::path::Path::new(&data_dir).join("config.mirror");
        std::fs::remove_file(&mirror).unwrap();
        let _ = std::fs::remove_file(format!("{path}.prev"));
        // Blow away 6 whole 512-byte blocks of the main container.
        let mut data = std::fs::read(&path).unwrap();
        zero_blocks(&mut data, &[0, 1, 5, 17, 39, 44]);
        std::fs::write(&path, &data).unwrap();
        reload_state(&path, &data_dir);
        assert!(unlock_config("s3cret-pw").unwrap(), "6 lost blocks must be rebuilt");
        assert_eq!(get_telegram_config().user_id, "usr-second");
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-resilient");
        // The rebuilt blocks were written back: the file is canonical again.
        let healed = std::fs::read(&path).unwrap();
        assert_eq!(healed, container::encode(&container::decode(&healed).unwrap()).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_main_config_falls_back_to_the_prev_generation_and_heals() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("prevgen");
        let (path, data_dir) = encrypted_fixture(&dir); // generation 1: usr-first
        set_telegram_user_id("usr-second").unwrap(); // generation 2; gen 1 -> .prev
        let prev = format!("{path}.prev");
        assert!(std::path::Path::new(&prev).exists(), "the last good file is rotated to .prev");
        let prev_bytes = std::fs::read(&prev).unwrap();
        assert!(is_config_file_encrypted(&prev_bytes));
        // No mirror and a fatally damaged main (all zeros): only .prev is left.
        let _ = std::fs::remove_file(std::path::Path::new(&data_dir).join("config.mirror"));
        std::fs::write(&path, vec![0u8; container::CONTAINER_SIZE]).unwrap();
        reload_state(&path, &data_dir);
        assert!(unlock_config("s3cret-pw").unwrap(), "the previous generation still opens");
        assert_eq!(get_telegram_config().user_id, "usr-first", "the previous generation is used");
        // The main file was healed with the copy that opened.
        let healed = std::fs::read(&path).unwrap();
        assert!(is_config_file_encrypted(&healed));
        assert_eq!(healed, prev_bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_main_config_falls_back_to_the_mirror_copy_and_heals() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("mirror");
        let (path, data_dir) = encrypted_fixture(&dir);
        set_telegram_user_id("usr-second").unwrap();
        let mirror = std::path::Path::new(&data_dir).join("config.mirror");
        let mirror_bytes = std::fs::read(&mirror).unwrap();
        // The main file is truncated (a half-written file) and the prev copy
        // is gone: the mirror in the data dir is the last copy left.
        std::fs::write(&path, &mirror_bytes[..100]).unwrap();
        let _ = std::fs::remove_file(format!("{path}.prev"));
        reload_state(&path, &data_dir);
        assert!(unlock_config("s3cret-pw").unwrap(), "the mirror copy still opens");
        assert_eq!(get_telegram_config().user_id, "usr-second", "the freshest copy is used");
        assert_eq!(std::fs::read(&path).unwrap(), mirror_bytes, "main healed from the mirror");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_config_is_restored_from_backups_instead_of_becoming_a_starter() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("deleted");
        // data_dir == dir, so config.json is the default path bootstrap seeds.
        let path = dir.join("config.json");
        let (p, d) = (path.to_string_lossy().to_string(), dir.to_string_lossy().to_string());
        *crypto_slot().write().unwrap_or_else(|e| e.into_inner()) = None;
        CONFIG_LOCKED.store(false, Ordering::SeqCst);
        let mut cfg = Config::default();
        cfg.config_path = p.clone();
        cfg.data_dir = d.clone();
        cfg.providers = default_provider_catalog();
        cfg.provider_order = default_provider_order();
        cfg.providers.get_mut("deepseek").unwrap().api_key = "sk-resilient".into();
        cfg.telegram.token = "999:tok".into();
        cfg.telegram_file_token = "999:tok".into();
        cfg.telegram.enabled = true;
        cfg.telegram.user_id = "usr-first".into();
        install_state(cfg);
        save_config().unwrap();
        unlock_config("s3cret-pw").unwrap();
        set_telegram_user_id("usr-second").unwrap(); // mirror = usr-second
        // The user deletes config.json.
        std::fs::remove_file(&path).unwrap();
        *account_slot().write().unwrap_or_else(|e| e.into_inner()) = String::new();
        let mut args = CliArgs::default();
        args.data_dir = d.clone();
        let loaded = Config::load(&args).unwrap();
        assert!(CONFIG_LOCKED.load(Ordering::SeqCst), "the backup must win over the starter");
        assert!(is_config_file_encrypted(&std::fs::read(&path).unwrap()), "main healed from the backup");
        assert_eq!(loaded.config_path, p);
        reload_state(&p, &d);
        assert!(unlock_config("s3cret-pw").unwrap());
        assert_eq!(get_telegram_config().user_id, "usr-second", "the freshest backup is used");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_legacy_json_envelope_is_upgraded_to_the_container_on_unlock() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("upgrade");
        let (path, data_dir) = encrypted_fixture(&dir);
        // Put the pre-container format back: the bare envelope JSON.
        let envelope = container::decode(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::write(&path, &envelope).unwrap();
        let _ = std::fs::remove_file(std::path::Path::new(&data_dir).join("config.mirror"));
        let _ = std::fs::remove_file(format!("{path}.prev"));
        assert!(is_config_file_encrypted(&envelope), "a legacy envelope still counts as encrypted");
        reload_state(&path, &data_dir);
        assert!(unlock_config("s3cret-pw").unwrap(), "a legacy envelope still unlocks");
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-resilient");
        let main = std::fs::read(&path).unwrap();
        assert_eq!(main.len(), container::CONTAINER_SIZE, "upgraded to the container");
        assert_eq!(&main[..8], b"THCFG1\0\0");
        assert!(std::path::Path::new(&data_dir).join("config.mirror").exists(), "mirror written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_a_provider_key_removes_it_from_the_config() {
        let _g = lock();
        let _env = EnvGuard::new();
        let dir = temp_dir("clearkey");
        let (path, data_dir) = encrypted_fixture(&dir);
        let ds = |v: &[ProviderSummary]| v.iter().find(|p| p.id == "deepseek").cloned().unwrap();
        let before = ds(&provider_summaries());
        assert!(before.has_key, "the fixture sets a deepseek key");
        assert!(before.key_hint.ends_with("ient"), "hint shows the last 4 chars: {}", before.key_hint);
        // An empty apiKey clears the key (what the settings UI's Remove key sends).
        set_provider_credentials("deepseek", Some(""), None).unwrap();
        let after = ds(&provider_summaries());
        assert!(!after.has_key, "hasKey must turn false");
        assert_eq!(after.key_hint, "");
        assert!(get_provider_config("deepseek").unwrap().api_key.is_empty());
        // Persisted: a restart + unlock still has no key, and the file is still
        // an encrypted container.
        assert!(is_config_file_encrypted(&std::fs::read(&path).unwrap()));
        reload_state(&path, &data_dir);
        assert!(unlock_config("s3cret-pw").unwrap());
        assert!(!ds(&provider_summaries()).has_key);
        assert!(get_provider_config("deepseek").unwrap().api_key.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_password_still_fails_with_damaged_main_and_backups_present() {
        let _g = lock();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let dir = temp_dir("wrongpw");
        let (path, data_dir) = encrypted_fixture(&dir);
        set_telegram_user_id("usr-second").unwrap();
        std::fs::write(&path, vec![7u8; 64]).unwrap();
        reload_state(&path, &data_dir);
        assert!(unlock_config("wrong-pw").is_err(), "a wrong password must never fall back");
        assert_eq!(get_telegram_config().user_id, "", "nothing applied");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_account_directories_are_a_safe_hash_of_the_username() {
        let _g = lock();
        let mut env = EnvGuard::new();
        let root = temp_dir("accounts");
        let r = root.to_string_lossy().to_string();
        env.set("XDG_CONFIG_HOME", &format!("{r}/config"));
        env.set("XDG_DATA_HOME", &format!("{r}/data"));
        env.set("XDG_STATE_HOME", &format!("{r}/state"));
        env.set("XDG_CACHE_HOME", &format!("{r}/cache"));
        env.set("HOME", &r);
        env.set("TELEGRAM_BOT_TOKEN", "");
        env.set("DATA_DIR", "");

        // The hash is deterministic, 32 lowercase hex chars (filesystem-safe:
        // no separators, no case folding, no length limits anywhere).
        let h = user_hash("zz-th-test-alice");
        assert_eq!(h.len(), 32, "hash = {h}");
        assert!(h.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)), "hash = {h}");
        assert_eq!(h, user_hash(" zz-th-test-alice "));
        assert_ne!(h, user_hash("zz-th-test-bob"));
        assert_eq!(h, user_hash("zz-th-test-alice"), "stable across calls");

        set_cli_args(CliArgs::default());
        assert!(activate_user("zz-th-test-alice").unwrap());
        let (cfg, data, state, cache) = xdg_base_dirs();
        let sub = format!("users/{}", user_hash("zz-th-test-alice"));
        assert_eq!(get_config_dir(), format!("{cfg}/{sub}"));
        assert_eq!(get_data_dir(), format!("{data}/{sub}"));
        assert_eq!(get_state_dir(), format!("{state}/{sub}"));
        assert_eq!(get_cache_dir(), format!("{cache}/{sub}"));
        assert_eq!(get_config_path(), format!("{cfg}/{sub}/config.json"));
        assert!(std::path::Path::new(&get_config_path()).exists(), "starter config in the account dir");
        // Another account gets its own directories and config file.
        assert!(activate_user("zz-th-test-bob").unwrap());
        assert_eq!(get_data_dir(), format!("{data}/users/{}", user_hash("zz-th-test-bob")));
        assert_ne!(get_config_path(), format!("{cfg}/{sub}/config.json"));
        // Same account again: nothing to do.
        assert!(!activate_user("zz-th-test-bob").unwrap());
        // Back to the system roots for the tests that follow.
        assert!(activate_user("").unwrap());
        assert_eq!(get_data_dir(), data);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_config_is_adopted_only_by_the_account_whose_password_opens_it() {
        let _g = lock();
        let mut env = EnvGuard::new();
        let root = temp_dir("adopt");
        let r = root.to_string_lossy().to_string();
        env.set("XDG_CONFIG_HOME", &format!("{r}/config"));
        env.set("XDG_DATA_HOME", &format!("{r}/data"));
        env.set("XDG_STATE_HOME", &format!("{r}/state"));
        env.set("XDG_CACHE_HOME", &format!("{r}/cache"));
        env.set("HOME", &r);
        env.set("TELEGRAM_BOT_TOKEN", "");
        env.set("DATA_DIR", "");
        set_cli_args(CliArgs::default());
        let _ = activate_user("");
        load_config_with(&CliArgs::default()).unwrap();
        // A plaintext pre-account config with a key (the legacy location: the
        // base config dir; no account is active, so the backend itself has no
        // config file there).
        let legacy = join_paths(&[&get_config_dir(), "config.json"]);
        assert_eq!(get_config_path(), "", "no pre-account config file is used");
        std::fs::create_dir_all(get_config_dir()).unwrap();
        std::fs::write(&legacy, r#"{"providers":{"deepseek":{"apiKey":"sk-legacy"}}}"#).unwrap();
        // Another account's login: plaintext is adoptable and gets encrypted.
        assert!(activate_user_with_password("zz-th-test-one", Some("pw-one")).unwrap());
        assert!(unlock_config("pw-one").unwrap());
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-legacy");
        assert!(!std::path::Path::new(&legacy).exists(), "legacy config moved into the account");
        // Put an encrypted legacy config back (encrypted with pw-one): a
        // second account whose password does not open it must leave it alone.
        let one_cfg = get_config_path();
        let enc = std::fs::read(&one_cfg).unwrap();
        std::fs::write(&legacy, &enc).unwrap();
        assert!(activate_user_with_password("zz-th-test-two", Some("pw-two")).unwrap());
        assert!(std::path::Path::new(&legacy).exists(), "a wrong password must not adopt the config");
        assert!(get_provider_config("deepseek").is_some() && get_provider_config("deepseek").unwrap().api_key.is_empty(), "two must not see one's key");
        // The right password adopts it.
        assert!(activate_user_with_password("zz-th-test-three", Some("pw-one")).unwrap());
        assert!(unlock_config("pw-one").unwrap());
        assert_eq!(get_provider_config("deepseek").unwrap().api_key, "sk-legacy");
        let _ = activate_user("");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn get_available_models_marks_free_models() {
        let _g = lock();
        let _env = EnvGuard::new();
        let mut cfg = Config::default();
        cfg.providers = default_provider_catalog();
        cfg.provider_order = [
            "deepseek", "zai", "gemini", "openai", "anthropic", "qwen", "minimax", "groq",
            "openrouter",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        install_state(cfg);
        set_cli_args(CliArgs::default());

        let models = get_available_models();
        let mut free = std::collections::BTreeSet::new();
        for m in &models {
            if m.free {
                free.insert(format!("{}/{}", m.provider, m.id));
            }
        }

        for want in [
            "openrouter/z-ai/glm-5.3:free",
            "openrouter/nvidia/nemotron-3.5-super-vl:free",
        ] {
            assert!(free.contains(want), "expected {want} to be marked free; free set: {free:?}");
        }

        // A model whose free tier only depends on the account's billing/plan
        // is billed under the same ID on the paid tier: it is a paid model,
        // not FREE.
        for paid in [
            "deepseek-chat",
            "gpt-4o",
            "glm-5.3",
            "zai/glm-5.3-flash",
            "zai/glm-4-flash",
            "gemini/gemini-4-hydrogen",
            "gemini/gemini-3.8-flash",
            "qwen/qwen3.8-flash",
            "groq/openai/gpt-oss-120b",
            "groq/moonshotai/kimi-k2-instruct",
        ] {
            for m in &models {
                let qualified = format!("{}/{}", m.provider, m.id);
                if paid != m.id && paid != qualified {
                    continue;
                }
                assert!(!m.free, "did not expect paid model {paid} to be marked free");
            }
        }
    }

    #[test]
    fn gemini_catalog_uses_current_models() {
        let gemini = &default_provider_catalog()["gemini"];
        assert_eq!(
            gemini.base_url, "https://generativelanguage.googleapis.com/v1beta/openai/",
            "unexpected Gemini base URL"
        );
        // Deprecated 2.5 models return 404 for projects without legacy access.
        for m in &gemini.models {
            assert!(
                m != "gemini-2.5-flash" && m != "gemini-2.5-pro",
                "deprecated model {m} must not be in the default catalog"
            );
        }
        for m in &gemini.free_models {
            assert!(gemini.models.contains(m), "free model {m} is not in the Gemini model list");
        }
        // Gemini's free tier depends on the project's billing status: same ID
        // on the paid tier, so no Gemini model is FREE.
        assert!(gemini.free_models.is_empty(), "did not expect free Gemini models");
        for want in ["gemini-4-hydrogen", "gemini-3.8-flash"] {
            assert!(gemini.models.iter().any(|m| m == want), "expected {want} in Gemini models");
        }
        // Thinking levels per https://ai.google.dev/gemini-api/docs/thinking.
        assert_eq!(
            thinking_levels_for_model("gemini-4-hydrogen"),
            Some(
                ["low", "medium", "high", "xhigh"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
            )
        );
        assert_eq!(
            thinking_levels_for_model("gemini-3.8-flash"),
            Some(["low", "medium", "high"].iter().map(|s| s.to_string()).collect::<Vec<_>>())
        );
    }

    #[test]
    fn merge_provider_config_extends_catalog() {
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let catalog = ProviderCredentials {
            api_key: String::new(),
            base_url: "https://catalog.example/v1".to_string(),
            models: strings(&["catalog-a", "catalog-free"]),
            free_models: strings(&["catalog-free"]),
        };

        // An older config.json that pins its own model list must not hide the
        // catalog models (e.g. a free model added by a catalog update).
        let merged = merge_provider_config(
            &catalog,
            &ProviderCredentials {
                api_key: "k".to_string(),
                base_url: "https://custom.example/v1".to_string(),
                models: strings(&["mine", "catalog-a"]),
                free_models: strings(&["mine"]),
            },
        );
        assert_eq!(merged.models, strings(&["mine", "catalog-a", "catalog-free"]));
        assert_eq!(merged.free_models, strings(&["mine", "catalog-free"]));
        assert_eq!(merged.api_key, "k");
        assert_eq!(merged.base_url, "https://custom.example/v1");

        // An empty entry leaves the catalog untouched.
        let untouched = merge_provider_config(&catalog, &ProviderCredentials::default());
        assert_eq!(untouched.api_key, "");
        assert_eq!(untouched.base_url, catalog.base_url);
        assert_eq!(untouched.models, catalog.models);
        assert_eq!(untouched.free_models, catalog.free_models);

        // A provider unknown to the catalog keeps exactly its configured models.
        let custom = merge_provider_config(
            &ProviderCredentials::default(),
            &ProviderCredentials {
                api_key: String::new(),
                base_url: "https://custom.example/v1".to_string(),
                models: strings(&["x", "x", "y"]),
                free_models: Vec::new(),
            },
        );
        assert_eq!(custom.models, strings(&["x", "y"]));
    }

    #[test]
    fn starter_providers_do_not_pin_catalog_contents() {
        let providers = starter_providers();
        assert_eq!(providers.len(), default_provider_catalog().len());
        for (name, p) in &providers {
            assert!(
                p.api_key.is_empty()
                    && p.base_url.is_empty()
                    && p.models.is_empty()
                    && p.free_models.is_empty(),
                "starter provider {name} must only carry an API key slot: {p:?}"
            );
        }
    }

    // Development-time check (never run by the app): it verifies the built-in
    // catalog, and every model list in a config file, against the providers'
    // live GET /models endpoints. Opt in with UA_CHECK_LIVE_MODELS=1;
    // optionally point UA_CONFIG at a config.json to check its (keyed)
    // providers too. Not ported here: it needs an HTTP client that th-config
    // deliberately does not carry.

    // The default directories follow the XDG Base Directory Specification:
    // config in $XDG_CONFIG_HOME/thunderhead, data in $XDG_DATA_HOME/thunderhead,
    // state (logs) in $XDG_STATE_HOME/thunderhead, cache in $XDG_CACHE_HOME/thunderhead.
    #[test]
    fn xdg_directories_are_the_defaults() {
        let _g = lock();
        let base = temp_dir("xdg");
        let mut env = EnvGuard::new();
        env.set("XDG_CONFIG_HOME", &join_paths(&[&base.to_string_lossy(), "config"]));
        env.set("XDG_DATA_HOME", &join_paths(&[&base.to_string_lossy(), "share"]));
        env.set("XDG_STATE_HOME", &join_paths(&[&base.to_string_lossy(), "state"]));
        env.set("XDG_CACHE_HOME", &join_paths(&[&base.to_string_lossy(), "cache"]));
        env.set("DATA_DIR", "");
        env.set("CONFIG_PATH", "");
        set_cli_args(CliArgs::default());

        load_config().expect("load_config");

        let checks = [
            ("data", get_data_dir(), join_paths(&[&base.to_string_lossy(), "share", "thunderhead"])),
            (
                "logs (state)",
                get_logs_dir(),
                join_paths(&[&base.to_string_lossy(), "state", "thunderhead", "logs"]),
            ),
            (
                "artifacts",
                get_artifacts_dir(),
                join_paths(&[&base.to_string_lossy(), "share", "thunderhead", "artifacts"]),
            ),
            (
                "config dir",
                get_config_path(),
                String::new(), // no config file before an account is active
            ),
            ("cache", get_cache_dir(), join_paths(&[&base.to_string_lossy(), "cache", "thunderhead"])),
        ];
        for (name, got, want) in &checks {
            assert_eq!(got, want, "{name} dir");
        }
        assert_eq!(
            get_config_dir(),
            join_paths(&[&base.to_string_lossy(), "config", "thunderhead"])
        );
        assert_eq!(get_state_dir(), join_paths(&[&base.to_string_lossy(), "state", "thunderhead"]));

        // Before any login there is no config file: the base config dir is
        // not created (the config is per account, see below); the data/state
        // directories are created.
        assert_eq!(get_config_path(), "", "no pre-account config file");
        assert!(
            !std::path::Path::new(&join_paths(&[
                &base.to_string_lossy(),
                "config",
                "thunderhead",
                "config.json"
            ]))
            .exists(),
            "a pre-account config.json must not be created"
        );
        for dir in [get_data_dir(), get_logs_dir(), get_artifacts_dir(), get_cache_dir()] {
            let meta = std::fs::metadata(&dir);
            assert!(matches!(meta, Ok(ref m) if m.is_dir()), "directory {dir} was not created");
        }

        // The first login activates the account; its starter config is written
        // to the account's own config dir (users/<hash>/config.json) with
        // exactly the Go starter fields.
        assert!(activate_user("zz-th-test-xdg").unwrap());
        let acct_cfg = join_paths(&[
            &base.to_string_lossy(),
            "config",
            "thunderhead",
            "users",
            &user_hash("zz-th-test-xdg"),
            "config.json",
        ]);
        assert_eq!(get_config_path(), acct_cfg);
        assert!(std::path::Path::new(&acct_cfg).exists(), "starter config not created at {acct_cfg}");
        let raw = std::fs::read_to_string(&acct_cfg).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["defaultProvider"], "deepseek");
        assert_eq!(parsed["defaultModel"], "deepseek-flash");
        assert_eq!(parsed["logging"]["enabled"], true);
        assert_eq!(parsed["logging"]["dir"], get_logs_dir());
        assert_eq!(parsed["artifacts"]["dir"], get_artifacts_dir());
        for (name, p) in parsed["providers"].as_object().unwrap() {
            assert_eq!(p.as_object().unwrap().len(), 1, "provider {name} must only have apiKey");
            assert_eq!(p["apiKey"], "");
        }
        let _ = activate_user("");
        let _ = std::fs::remove_dir_all(&base);
    }

    // An explicit -data-dir / DATA_DIR keeps the single-root layout:
    // config.json, logs/ and artifacts/ inside that directory.
    #[test]
    fn explicit_data_dir_keeps_single_root() {
        let _g = lock();
        let root = temp_dir("explicit");
        let root_s = root.to_string_lossy().to_string();
        let mut env = EnvGuard::new();
        env.set("DATA_DIR", &root_s);
        env.set("CONFIG_PATH", "");
        env.set("XDG_CONFIG_HOME", &join_paths(&[&root_s, "xdg-config"]));
        env.set("XDG_DATA_HOME", &join_paths(&[&root_s, "xdg-data"]));
        env.set("XDG_STATE_HOME", &join_paths(&[&root_s, "xdg-state"]));
        env.set("XDG_CACHE_HOME", &join_paths(&[&root_s, "xdg-cache"]));
        set_cli_args(CliArgs::default());

        load_config().expect("load_config");

        assert_eq!(get_data_dir(), root_s);
        assert_eq!(get_logs_dir(), join_paths(&[&root_s, "logs"]));
        assert_eq!(get_artifacts_dir(), join_paths(&[&root_s, "artifacts"]));
        assert_eq!(get_config_path(), join_paths(&[&root_s, "config.json"]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_config_is_not_overwritten() {
        let _g = lock();
        let _env = EnvGuard::new();
        let root = temp_dir("existing");
        let root_s = root.to_string_lossy().to_string();
        let cfg_path = join_paths(&[&root_s, "config.json"]);
        std::fs::write(&cfg_path, r#"{"defaultProvider":"zai","defaultModel":"glm-5.3"}"#).unwrap();
        let args = CliArgs { data_dir: root_s.clone(), ..CliArgs::default() };
        // data_dir makes default_cfg_path == <root>/config.json.
        let cfg = Config::load(&args).expect("load");
        assert_eq!(cfg.default_provider, "zai");
        assert_eq!(cfg.default_model, "glm-5.3");
        assert_eq!(cfg.providers["zai"].base_url, "https://api.z.ai/api/paas/v4");
        // The file we wrote is untouched (create_new fails silently).
        let raw = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(raw.contains("zai"), "existing config must not be overwritten");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cli_flags_override_config_file() {
        let _g = lock();
        let _env = EnvGuard::new();
        let root = temp_dir("cli");
        let root_s = root.to_string_lossy().to_string();
        let cfg_path = join_paths(&[&root_s, "config.json"]);
        std::fs::write(
            &cfg_path,
            r#"{"defaultProvider":"zai","providers":{"openai":{"apiKey":"filekey"}}}"#,
        )
        .unwrap();
        let args = CliArgs {
            data_dir: root_s.clone(),
            config_path: cfg_path.clone(),
            provider: "openai".to_string(),
            api_key: "clikey".to_string(),
            model: "gpt-4o".to_string(),
            session_logs: false,
            ..CliArgs::default()
        };
        load_config_with(&args).expect("load_config_with");
        assert_eq!(get_default_provider_and_model(), ("openai".to_string(), "gpt-4o".to_string()));
        let p = get_provider_config("openai").unwrap();
        assert_eq!(p.api_key, "clikey");
        // gpt-4o is already in the catalog, so the list is unchanged (no duplicate).
        assert_eq!(p.models, vec!["gpt-6.2-sol", "gpt-4o", "o3-mini"]);
        let llm = get_llm_config();
        assert_eq!(llm.provider, "openai");
        assert_eq!(llm.api_key, "clikey");
        assert_eq!(llm.model, "gpt-4o");
        assert_eq!(llm.base_url, "https://api.openai.com/v1");
        assert!(!is_session_logging_enabled());

        // A CLI model unknown to the catalog is prepended to its provider's list.
        let args2 = CliArgs {
            data_dir: root_s.clone(),
            config_path: cfg_path.clone(),
            provider: "openai".to_string(),
            model: "my-model".to_string(),
            ..CliArgs::default()
        };
        load_config_with(&args2).expect("load_config_with");
        let p = get_provider_config("openai").unwrap();
        assert_eq!(p.models, vec!["my-model", "gpt-6.2-sol", "gpt-4o", "o3-mini"]);
        assert_eq!(get_default_provider_and_model(), ("openai".to_string(), "my-model".to_string()));
        set_cli_args(CliArgs::default());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defaults_without_config_file_select_provider_with_credentials() {
        let _g = lock();
        let _env = EnvGuard::new();
        let root = temp_dir("defaults");
        let root_s = root.to_string_lossy().to_string();
        let cfg_path = join_paths(&[&root_s, "config.json"]);
        std::fs::write(&cfg_path, r#"{"providers":{"zai":{"apiKey":"k"}}}"#).unwrap();
        let args = CliArgs { data_dir: root_s.clone(), ..CliArgs::default() };
        let cfg = Config::load(&args).expect("load");
        assert_eq!(cfg.default_provider, "zai");
        assert_eq!(cfg.default_model, "glm-5.3");
        assert_eq!(cfg.resolve_provider_for_model("glm-5.3"), Some("zai".to_string()));
        assert_eq!(cfg.resolve_provider_for_model("nope"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_args_reads_go_style_flags() {
        let args = parse_args(
            [
                "-ip", "0.0.0.0", "--port=9090", "-display=:1", "-dpi", "96", "-size=10.5",
                "-spacing", "2", "-whiteonblack", "-provider", "openai", "-key=k", "-model",
                "gpt-4o", "-base-url", "http://x/v1", "-config", "/tmp/c.json", "-data-dir",
                "/tmp/d", "-session-logs=false", "positional", "-ignored",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .expect("parse");
        assert_eq!(args.bind_ip, "0.0.0.0");
        assert_eq!(args.bind_port, 9090);
        assert_eq!(args.display, ":1");
        assert_eq!(args.dpi, 96.0);
        assert_eq!(args.size, 10.5);
        assert_eq!(args.spacing, 2.0);
        assert!(args.wonb);
        assert_eq!(args.provider, "openai");
        assert_eq!(args.api_key, "k");
        assert_eq!(args.model, "gpt-4o");
        assert_eq!(args.base_url, "http://x/v1");
        assert_eq!(args.config_path, "/tmp/c.json");
        assert_eq!(args.data_dir, "/tmp/d");
        assert!(!args.session_logs);

        let defaults = parse_args(Vec::<String>::new()).expect("parse empty");
        assert_eq!(defaults, CliArgs::default());
        assert!(defaults.session_logs);
        assert_eq!(defaults.bind_ip, "127.0.0.1");
        assert_eq!(defaults.bind_port, 8080);
        assert_eq!(defaults.display, ":0");
        assert_eq!(defaults.dpi, 72.0);
        assert_eq!(defaults.size, 9.0);
        assert_eq!(defaults.spacing, 1.5);
        assert_eq!(defaults.hinting, "none");
        assert_eq!(defaults.fontfile, "internal/config/assets/fonts/JetBrainsMono-Regular.ttf");

        assert!(matches!(parse_args(["-bogus".to_string()]), Err(ConfigError::UnknownFlag(_))));
        assert!(matches!(parse_args(["-port".to_string()]), Err(ConfigError::MissingValue { .. })));
        assert!(matches!(
            parse_args(["-port=notanumber".to_string()]),
            Err(ConfigError::InvalidValue { .. })
        ));
    }

    #[test]
    fn path_helpers_match_go_filepath() {
        assert_eq!(clean_path(""), ".");
        assert_eq!(clean_path("/"), "/");
        assert_eq!(clean_path("a//b/"), "a/b");
        assert_eq!(clean_path("./a/./b"), "a/b");
        assert_eq!(clean_path("a/b/.."), "a");
        assert_eq!(clean_path("/.."), "/");
        assert_eq!(clean_path("../a"), "../a");
        assert_eq!(join_paths(&["/a", "b"]), "/a/b");
        assert_eq!(join_paths(&["/a", "/b"]), "/a/b");
        assert_eq!(join_paths(&[""]), "");
        assert_eq!(parent_dir("config.json"), ".");
        assert_eq!(parent_dir("/a/b"), "/a");
        assert_eq!(parent_dir("/"), "/");
        assert_eq!(parent_dir("a/"), "a");
    }

    /// Go's `xdgHome` ignores a relative XDG value (the specification requires
    /// an absolute path) and `expandHome` only replaces a leading `~`.
    #[test]
    fn xdg_home_ignores_relative_and_expand_home_expands_tilde() {
        let _g = lock();
        let base = temp_dir("xdgrel");
        let home = join_paths(&[&base.to_string_lossy(), "home"]);
        let mut env = EnvGuard::new();
        env.set("HOME", &home);

        // A relative XDG value is ignored: the default under $HOME is used.
        env.set("XDG_CONFIG_HOME", "relative/xdg");
        assert_eq!(xdg_home("XDG_CONFIG_HOME", ".config"), join_paths(&[&home, ".config"]));
        // An absolute value is used, trimmed like Go's strings.TrimSpace.
        env.set("XDG_CONFIG_HOME", "  /abs/xdg  ");
        assert_eq!(xdg_home("XDG_CONFIG_HOME", ".config"), "/abs/xdg");
        // An empty value falls back to the home default too.
        env.set("XDG_DATA_HOME", "");
        assert_eq!(xdg_home("XDG_DATA_HOME", ".local/share"), join_paths(&[&home, ".local/share"]));

        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/music"), join_paths(&[&home, "music"]));
        assert_eq!(expand_home("  ~/notes  "), join_paths(&[&home, "notes"]));
        assert_eq!(expand_home("/etc/x"), "/etc/x");
        assert_eq!(expand_home("relative/y"), "relative/y");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn thinking_levels_cover_every_thinking_model() {
        assert_eq!(thinking_levels_for_model("gpt-4o"), None);
        assert_eq!(thinking_levels_for_model("deepseek-flash"), None);
        assert_eq!(
            thinking_levels_for_model("claude-opus-4-6"),
            Some(["low", "medium", "high", "max"].iter().map(|s| s.to_string()).collect())
        );
        assert_eq!(
            thinking_levels_for_model("gemini-2.5-flash"),
            Some(["none", "low", "medium", "high"].iter().map(|s| s.to_string()).collect())
        );
        assert_eq!(
            thinking_levels_for_model("gemini-3.5-flash-lite"),
            Some(["minimal", "low", "medium", "high"].iter().map(|s| s.to_string()).collect())
        );
    }

    #[test]
    fn is_free_model_is_case_insensitive_and_trims() {
        let free = vec![" z-ai/glm-5.3:free ".to_string()];
        assert!(is_free_model(&free, "Z-AI/GLM-5.3:FREE"));
        assert!(!is_free_model(&free, "z-ai/glm-5.3"));
        assert!(!is_free_model(&[], "anything"));
    }

    #[test]
    fn telegram_config_parses_and_env_overrides_the_token() {
        let _g = lock();
        let root = temp_dir("telegram");
        let root_s = root.to_string_lossy().to_string();
        let cfg_path = join_paths(&[&root_s, "config.json"]);
        std::fs::write(
            &cfg_path,
            r#"{"telegram":{"token":"file-token","allowedUserIds":[42,43]}}"#,
        )
        .unwrap();
        let mut env = EnvGuard::new();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let args = CliArgs {
            data_dir: root_s.clone(),
            config_path: cfg_path.clone(),
            ..CliArgs::default()
        };

        // A token configured without `enabled` turns the bot on.
        let cfg = Config::load(&args).expect("load");
        assert!(cfg.telegram.enabled);
        assert_eq!(cfg.telegram.token, "file-token");
        assert_eq!(cfg.telegram.allowed_user_ids, vec![42, 43]);

        // A token saved in the config file (the settings UI) wins over the
        // environment.
        env.set("TELEGRAM_BOT_TOKEN", "  env-token  ");
        let cfg = Config::load(&args).expect("load");
        assert_eq!(cfg.telegram.token, "file-token");
        assert!(cfg.telegram.enabled);

        // With no token in the file, TELEGRAM_BOT_TOKEN is used.
        std::fs::write(&cfg_path, r#"{"telegram":{"allowedUserIds":[42]}}"#).unwrap();
        let cfg = Config::load(&args).expect("load");
        assert_eq!(cfg.telegram.token, "env-token");
        assert!(cfg.telegram.enabled);

        // An explicit `enabled: false` keeps the bot off even with a token.
        std::fs::write(&cfg_path, r#"{"telegram":{"enabled":false,"token":"t"}}"#).unwrap();
        let cfg = Config::load(&args).expect("load");
        assert!(!cfg.telegram.enabled);
        assert_eq!(cfg.telegram.token, "t");

        // With no config and no token the integration is off/empty.
        std::fs::write(&cfg_path, r#"{}"#).unwrap();
        env.set("TELEGRAM_BOT_TOKEN", "");
        let cfg = Config::load(&args).expect("load");
        assert_eq!(cfg.telegram, TelegramConfig::default());
        load_config_with(&args).expect("load_config_with");
        assert_eq!(get_telegram_config(), TelegramConfig::default());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fonts_contains_the_embedded_ttf() {
        let font = fonts();
        assert!(font.len() > 1000);
        assert_eq!(&font[..4], &[0x00, 0x01, 0x00, 0x00], "TTF magic");
    }
}
