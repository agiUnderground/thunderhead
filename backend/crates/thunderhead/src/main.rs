//! The Thunderhead backend binary (port of `backend/cmd/server/main.go`).

use std::path::Path;
use std::sync::Arc;

use thunderhead::{AppState, buildinfo, serve};

#[tokio::main]
async fn main() {
    let args = match th_config::parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("Failed to parse flags: {e}");
            std::process::exit(2);
        }
    };
    // Install the parsed flags before anything reads them: the bind address
    // (`-ip`, `-port`), the X display (`-display`) and the CLI overrides are
    // read back from the config's CLI state (`th_config::bind_ip()`, …), as
    // Go's `flag` globals are (start.sh passes `-ip=${BIND_IP:-}`, which is
    // empty in the container so the server must listen on all interfaces).
    th_config::set_cli_args(args.clone());
    eprintln!("Thunderhead backend {}", buildinfo::string());

    // Load the optional config file and merge CLI flags.
    if let Err(e) = th_config::load_config_with(&args) {
        eprintln!("Failed to load configuration: {e}");
        std::process::exit(1);
    }

    // Initialize persistent storage directories (logs & artifacts).
    if let Err(e) = th_storage::init_storage() {
        eprintln!("Warning: Failed to initialize persistent storage: {e}");
    }

    // Initialize the SQLite database for users, workspaces and inventory.
    // The database was called useless-agent.db before the rename: move it
    // (with its WAL files) to the new name once so existing data is kept.
    let data_dir = th_config::get_data_dir();
    let db_path = format!("{}/thunderhead.db", data_dir.trim_end_matches('/'));
    let legacy_path = format!("{}/useless-agent.db", data_dir.trim_end_matches('/'));
    migrate_legacy_db(&legacy_path, &db_path);
    if let Err(e) = th_db::init_db(&db_path) {
        eprintln!("Failed to initialize SQLite database at {db_path}: {e}");
        std::process::exit(1);
    }
    eprintln!("SQLite database initialized at {db_path}");

    // Disposable containers are purged by docker-controller on its own
    // startup; drop the inventory rows that pointed at them.
    match th_db::delete_all_disposable_servers() {
        Ok(n) if n > 0 => {
            eprintln!("Removed {n} disposable inventory row(s) from a previous session");
        }
        Ok(_) => {}
        Err(e) => eprintln!("Warning: could not remove disposable inventory rows: {e}"),
    }

    // Initialize the LLM provider registry.
    if let Err(e) = th_llm::initialize_llm() {
        eprintln!("Failed to initialize LLM: {e}");
        std::process::exit(1);
    }

    // Register the Concept space execution engine (Go: the concept-space
    // package's `init()` calls `executionengine.Register(New())`).
    thunderhead::execution_engine::register();

    // Duplicate every application log line to stdout and stream it to the
    // WebSocket clients and the persistent session log (Go's
    // `setupLogStreaming` / `LogWriter`).
    if let Err(e) = thunderhead::log_stream::install() {
        eprintln!("Warning: Failed to setup log streaming: {e}");
    }

    let state = AppState::new();

    // Start the private Telegram bot when a token is configured
    // (`telegram` in config.json or TELEGRAM_BOT_TOKEN). It long-polls
    // Telegram in the background; no network is not an error.
    if thunderhead::telegram::spawn_if_enabled(Arc::clone(&state)) {
        eprintln!("Telegram bot polling started");
    }

    // Load the selected Whisper model in the background so the first voice
    // transcription does not wait for the model to load.
    let whisper = state.whisper_manager();
    std::thread::spawn(move || whisper.warmup());

    let addr = join_host_port(&th_config::bind_ip(), th_config::bind_port());
    eprintln!("Server running on http://{addr}");
    if let Err(e) = serve(&addr, Arc::clone(&state)).await {
        eprintln!("Server error: {e}");
        std::process::exit(1);
    }
}

/// Go's `net.JoinHostPort(ip, port)`: an empty `-ip` (what start.sh passes
/// when `BIND_IP` is unset: `-ip=`) means every interface, `0.0.0.0`, and an
/// IPv6 literal is bracketed. Rust's `TcpListener::bind(":8080")` cannot parse
/// Go's bare `":8080"` form (it fails the name lookup with "Name or service
/// not known"), so the host part is spelled out here.
fn join_host_port(ip: &str, port: u16) -> String {
    let ip = ip.trim();
    if ip.is_empty() {
        return format!("0.0.0.0:{port}");
    }
    if ip.contains(':') && !ip.starts_with('[') {
        return format!("[{ip}]:{port}");
    }
    format!("{ip}:{port}")
}

/// Rename the pre-rename database (and its -wal/-shm files) to the new name
/// when the new file does not exist yet. If both exist, the new one wins and
/// the old file is left untouched.
fn migrate_legacy_db(legacy_path: &str, db_path: &str) {
    if Path::new(db_path).exists() {
        return;
    }
    if !Path::new(legacy_path).exists() {
        return;
    }
    for suffix in ["", "-wal", "-shm"] {
        let from = format!("{legacy_path}{suffix}");
        let to = format!("{db_path}{suffix}");
        if !Path::new(&from).exists() {
            continue;
        }
        if let Err(e) = std::fs::rename(&from, &to) {
            eprintln!("Warning: could not rename {from} to {to}: {e}");
            return;
        }
    }
    eprintln!("Migrated database {legacy_path} -> {db_path}");
}
