//! SQLite persistence for the Thunderhead backend: users, auth sessions,
//! workspaces (with sessions and tasks) and the server inventory.
//!
//! Port of `backend/internal/db/db.go`. The SQLite schema, the SQL queries
//! and the column types are identical to the Go version, so a database file
//! is interchangeable between the Go and Rust builds.

use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::Rng;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

/// Auth session lifetime (7 days).
pub const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Task statuses persisted in `workspace_tasks`. Kept in sync with `th-task`
/// and the engine.
pub const WORKSPACE_TASK_STATUS_QUEUED: &str = "in-the-queue";
pub const WORKSPACE_TASK_STATUS_IN_PROGRESS: &str = "in-progress";

const MAX_STARRED_MODELS: usize = 200;
const MAX_STARRED_KEY_LEN: usize = 200;
/// Go's `bcrypt.DefaultCost` (the Rust bcrypt crate defaults to 12).
const BCRYPT_COST: u32 = 10;

/// Errors returned by the database layer.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("username already exists")]
    UserExists,
    #[error("invalid username or password")]
    InvalidCreds,
    #[error("not found")]
    NotFound,
    #[error("cannot delete default or last workspace")]
    CannotDeleteLast,
    #[error("database not initialized")]
    NotInitialized,
    #[error("username must be between 2 and 64 characters")]
    InvalidUsername,
    #[error("password must be at least 4 characters")]
    InvalidPassword,
    #[error("workspace name is required")]
    WorkspaceNameRequired,
    #[error("server IP is required")]
    ServerIpRequired,
    #[error("hash password: {0}")]
    HashPassword(String),
    #[error("create db dir: {0}")]
    CreateDbDir(std::io::Error),
    #[error("open sqlite: {0}")]
    OpenSqlite(rusqlite::Error),
    #[error("exec pragma {pragma:?}: {source}")]
    ExecPragma {
        pragma: String,
        #[source]
        source: rusqlite::Error,
    },
    #[error("init schema: {0}")]
    InitSchema(rusqlite::Error),
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

/// A registered user.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
    #[serde(rename = "activeWorkspaceId", default, skip_serializing_if = "String::is_empty")]
    pub active_workspace_id: String,
    /// `"<provider>/<model id>"` keys the user starred in the model picker;
    /// starred models are listed first. Stored as a JSON array.
    #[serde(rename = "starredModels", default, skip_serializing_if = "Vec::is_empty")]
    pub starred_models: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
}

/// A persisted auth session token.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    pub token: String,
    #[serde(rename = "userId")]
    pub user_id: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64, // Unix ms
    #[serde(rename = "createdAt")]
    pub created_at: i64, // Unix ms
}

/// A browser session tracked inside a workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSession {
    pub id: String,
    pub ip: String,
    pub name: String,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub maximized: bool,
}

/// A task row tracked inside a workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceTask {
    pub id: String,
    #[serde(rename = "sessionId", default, skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    #[serde(rename = "sessionIp", default, skip_serializing_if = "String::is_empty")]
    pub session_ip: String,
    /// What created the task: "web" (the web UI) or an integration id
    /// ("telegram"); empty when unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(rename = "thinkingLevel", default, skip_serializing_if = "String::is_empty")]
    pub thinking_level: String,
    #[serde(rename = "executionEngine", default, skip_serializing_if = "String::is_empty")]
    pub execution_engine: String,
    #[serde(
        rename = "executionEngineVersion",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub execution_engine_version: String,
    #[serde(rename = "sequenceNumber", default, skip_serializing_if = "is_zero_i32")]
    pub sequence_number: i32,
    #[serde(rename = "createdAt", default, skip_serializing_if = "is_zero_i64")]
    pub created_at: i64,
    #[serde(rename = "completedAt", default, skip_serializing_if = "is_zero_i64")]
    pub completed_at: i64,
    /// The user's verdict of the finished task: "approved" | "rejected".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub feedback: String,
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

/// A workspace with its sessions, tasks and picker selection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceWithState {
    pub id: String,
    pub name: String,
    #[serde(rename = "isDefault")]
    pub is_default: bool,
    pub fps: i32,
    #[serde(rename = "tokenUsage")]
    pub token_usage: i64,
    #[serde(rename = "networkUsage")]
    pub network_usage: i64,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
    #[serde(default)]
    pub sessions: Vec<WorkspaceSession>,
    #[serde(default)]
    pub tasks: Vec<WorkspaceTask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<WorkspaceSelection>,
}

/// The picker state of a workspace, persisted so a browser reload keeps the
/// chosen model and execution engine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<EngineSelection>,
}

/// The selected model in the picker.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSelection {
    #[serde(rename = "modelId", default)]
    pub model_id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(rename = "thinkingLevel", default)]
    pub thinking_level: String,
}

/// The selected execution engine in the picker.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineSelection {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
}

/// A server in the user's inventory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryServer {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub description: String,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
    /// Marks a row backed by a temporary Docker container that is destroyed
    /// together with the row.
    #[serde(rename = "isDisposable")]
    pub is_disposable: bool,
    #[serde(rename = "containerId", default, skip_serializing_if = "String::is_empty")]
    pub container_id: String,
    /// Desktop environment of a disposable ("kde", "xfce").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub desktop: String,
}

static DB: OnceLock<Mutex<Option<Connection>>> = OnceLock::new();

fn db_cell() -> &'static Mutex<Option<Connection>> {
    DB.get_or_init(|| Mutex::new(None))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_id(prefix: &str) -> String {
    let mut b = [0u8; 12];
    rand::rng().fill_bytes(&mut b);
    format!("{prefix}_{}", hex::encode(b))
}

fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

fn hash_password(password: &str) -> Result<String, DbError> {
    // Go's x/crypto/bcrypt rejects passwords longer than 72 bytes.
    if password.len() > 72 {
        return Err(DbError::HashPassword("bcrypt: password length exceeds 72 bytes".to_string()));
    }
    // Go's GenerateFromPassword emits `$2a$` hashes (cost 10).
    let parts = bcrypt::hash_with_result(password, BCRYPT_COST)
        .map_err(|e| DbError::HashPassword(e.to_string()))?;
    Ok(parts.format_for_version(bcrypt::Version::TwoA))
}

fn verify_password(password: &str, hash: &str) -> bool {
    matches!(bcrypt::verify(password, hash), Ok(true))
}

fn with_db<T>(f: impl FnOnce(&Connection) -> Result<T, DbError>) -> Result<T, DbError> {
    let guard = db_cell().lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(conn) => f(conn),
        None => Err(DbError::NotInitialized),
    }
}

fn with_db_mut<T>(f: impl FnOnce(&mut Connection) -> Result<T, DbError>) -> Result<T, DbError> {
    let mut guard = db_cell().lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(conn) => f(conn),
        None => Err(DbError::NotInitialized),
    }
}

const SCHEMA: &str = r#"
	CREATE TABLE IF NOT EXISTS users (
		id TEXT PRIMARY KEY,
		username TEXT UNIQUE NOT NULL COLLATE NOCASE,
		password_hash TEXT NOT NULL,
		created_at INTEGER NOT NULL
	);

	CREATE TABLE IF NOT EXISTS auth_sessions (
		token TEXT PRIMARY KEY,
		user_id TEXT NOT NULL,
		expires_at INTEGER NOT NULL,
		created_at INTEGER NOT NULL,
		FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
	);

	CREATE TABLE IF NOT EXISTS workspaces (
		id TEXT PRIMARY KEY,
		user_id TEXT NOT NULL,
		name TEXT NOT NULL,
		is_default INTEGER NOT NULL DEFAULT 0,
		created_at INTEGER NOT NULL,
		updated_at INTEGER NOT NULL,
		FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
	);

	CREATE TABLE IF NOT EXISTS workspace_sessions (
		id TEXT NOT NULL,
		workspace_id TEXT NOT NULL,
		ip TEXT NOT NULL,
		name TEXT NOT NULL,
		selected INTEGER NOT NULL DEFAULT 0,
		maximized INTEGER NOT NULL DEFAULT 0,
		sort_order INTEGER NOT NULL DEFAULT 0,
		PRIMARY KEY (workspace_id, id),
		FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
	);

	CREATE TABLE IF NOT EXISTS workspace_tasks (
		id TEXT NOT NULL,
		workspace_id TEXT NOT NULL,
		session_id TEXT NOT NULL DEFAULT '',
		session_ip TEXT NOT NULL DEFAULT '',
		status TEXT NOT NULL,
		message TEXT NOT NULL,
		model TEXT NOT NULL DEFAULT '',
		thinking_level TEXT NOT NULL DEFAULT '',
		execution_engine TEXT NOT NULL DEFAULT '',
		execution_engine_version TEXT NOT NULL DEFAULT '',
		source TEXT NOT NULL DEFAULT '',
		sequence_number INTEGER NOT NULL DEFAULT 0,
		created_at INTEGER NOT NULL DEFAULT 0,
		completed_at INTEGER NOT NULL DEFAULT 0,
		PRIMARY KEY (workspace_id, id),
		FOREIGN KEY (workspace_id) REFERENCES workspaces(id) ON DELETE CASCADE
	);

	CREATE TABLE IF NOT EXISTS inventory_servers (
		id TEXT PRIMARY KEY,
		user_id TEXT NOT NULL,
		name TEXT NOT NULL,
		ip TEXT NOT NULL,
		description TEXT NOT NULL DEFAULT '',
		created_at INTEGER NOT NULL,
		updated_at INTEGER NOT NULL,
		is_disposable INTEGER NOT NULL DEFAULT 0,
		container_id TEXT NOT NULL DEFAULT '',
		desktop TEXT NOT NULL DEFAULT '',
		FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
	);
	"#;

/// Safe migrations for existing databases ("duplicate column name" errors are
/// ignored, as in Go).
const MIGRATIONS: &[&str] = &[
    "ALTER TABLE users ADD COLUMN active_workspace_id TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE users ADD COLUMN starred_models TEXT NOT NULL DEFAULT '[]';",
    "ALTER TABLE workspaces ADD COLUMN fps INTEGER NOT NULL DEFAULT 15;",
    "ALTER TABLE workspaces ADD COLUMN selection TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE workspaces ADD COLUMN token_usage INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE workspaces ADD COLUMN network_usage INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE inventory_servers ADD COLUMN is_disposable INTEGER NOT NULL DEFAULT 0;",
    "ALTER TABLE inventory_servers ADD COLUMN container_id TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE inventory_servers ADD COLUMN desktop TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE inventory_servers ADD COLUMN container_id TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE workspace_tasks ADD COLUMN feedback TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE workspace_tasks ADD COLUMN execution_engine TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE workspace_tasks ADD COLUMN execution_engine_version TEXT NOT NULL DEFAULT '';",
    "ALTER TABLE workspace_tasks ADD COLUMN source TEXT NOT NULL DEFAULT '';",
];

/// Opens the SQLite database at `db_path` and ensures all tables exist.
pub fn init_db(db_path: impl AsRef<Path>) -> Result<(), DbError> {
    let db_path = db_path.as_ref();
    let mut guard = db_cell().lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;

    if let Some(dir) = db_path.parent() {
        if !dir.as_os_str().is_empty() && dir != Path::new(".") {
            std::fs::create_dir_all(dir).map_err(DbError::CreateDbDir)?;
        }
    }

    let conn = Connection::open(db_path).map_err(DbError::OpenSqlite)?;

    // SQLite works best with a single writer connection in-process (the
    // global mutex above serialises access like Go's SetMaxOpenConns(1)).
    let pragmas = [
        "PRAGMA journal_mode = WAL;",
        // After a checkpoint the WAL file is reused from the start; cap how
        // big the file may stay (SQLite never shrinks it by itself).
        "PRAGMA journal_size_limit = 16777216;",
        "PRAGMA foreign_keys = ON;",
        "PRAGMA busy_timeout = 5000;",
    ];
    for p in pragmas {
        conn.execute_batch(p)
            .map_err(|e| DbError::ExecPragma { pragma: p.to_string(), source: e })?;
    }

    conn.execute_batch(SCHEMA).map_err(DbError::InitSchema)?;

    for m in MIGRATIONS {
        let _ = conn.execute_batch(m); // ignore "duplicate column name" errors
    }

    // Expired auth sessions are dead rows: reclaim them on startup so a long
    // history of logins does not stay in the database and the WAL forever.
    let _ = conn.execute("DELETE FROM auth_sessions WHERE expires_at <= ?1", params![now_ms()]);

    *guard = Some(conn);
    Ok(())
}

// ---------------------------------------------------------------------------
// Decoding helpers
// ---------------------------------------------------------------------------

/// Parses the stored selection JSON; "" or invalid data means "no selection".
fn decode_workspace_selection(raw: &str) -> Option<WorkspaceSelection> {
    if raw.is_empty() {
        return None;
    }
    let sel: WorkspaceSelection = match serde_json::from_str(raw) {
        Ok(s) => s,
        Err(_) => return None,
    };
    if sel.model.is_none() && sel.engine.is_none() {
        return None;
    }
    Some(sel)
}

/// Persists the picker state of a workspace.
pub fn set_workspace_selection(
    user_id: &str,
    workspace_id: &str,
    sel: &WorkspaceSelection,
) -> Result<(), DbError> {
    let encoded = serde_json::to_string(sel)?;
    with_db(|conn| {
        let n = conn.execute(
            "UPDATE workspaces SET selection = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4",
            params![encoded, now_ms(), workspace_id, user_id],
        )?;
        if n == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Users and auth sessions
// ---------------------------------------------------------------------------

/// Creates a new user with a salted bcrypt password hash and a Default
/// workspace.
pub fn register_user(username: &str, password: &str) -> Result<User, DbError> {
    let username = username.trim();
    // Report an uninitialised database before anything else (as the single
    // locked closure used to).
    with_db(|_| Ok(()))?;
    if username.len() < 2 || username.len() > 64 {
        return Err(DbError::InvalidUsername);
    }
    if password.len() < 4 {
        return Err(DbError::InvalidPassword);
    }
    // bcrypt (tens of milliseconds) runs outside the global connection lock:
    // holding it would stall every other query in the process.
    let hash = hash_password(password)?;
    with_db_mut(|conn| {
        let now = now_ms();
        let user = User {
            id: new_id("usr"),
            username: username.to_string(),
            active_workspace_id: String::new(),
            starred_models: Vec::new(),
            created_at: now,
        };

        let tx = conn.transaction()?;
        let res = tx.execute(
            "INSERT INTO users (id, username, password_hash, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user.id, user.username, hash, user.created_at],
        );
        if let Err(e) = res {
            if e.to_string().to_lowercase().contains("unique") {
                return Err(DbError::UserExists);
            }
            return Err(DbError::Sqlite(e));
        }

        // Create Default workspace for the new user
        let ws_id = new_id("ws");
        tx.execute(
            "INSERT INTO workspaces (id, user_id, name, is_default, created_at, updated_at) VALUES (?1, ?2, 'Default', 1, ?3, ?4)",
            params![ws_id, user.id, now, now],
        )?;

        tx.commit()?;
        Ok(user)
    })
}

/// Verifies username and password against the salted bcrypt hash.
pub fn authenticate_user(username: &str, password: &str) -> Result<User, DbError> {
    let username = username.trim();
    // Read the row under the connection lock, verify the bcrypt hash outside
    // it: verification takes tens of milliseconds, and the single global
    // connection mutex would otherwise stall every other query (each
    // authenticated request validates its token through it) for that long.
    let row = with_db(|conn| {
        let row = conn
            .query_row(
                "SELECT id, username, password_hash, active_workspace_id, starred_models, created_at FROM users WHERE username = ?1",
                params![username],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?;
        Ok(row)
    })?;
    let Some((id, username, hash, active_workspace_id, starred, created_at)) = row else {
        return Err(DbError::InvalidCreds);
    };
    if !verify_password(password, &hash) {
        return Err(DbError::InvalidCreds);
    }
    Ok(User {
        id,
        username,
        active_workspace_id,
        starred_models: decode_starred_models(&starred),
        created_at,
    })
}

/// Creates a new persisted session token with the given TTL.
pub fn create_auth_session(user_id: &str, ttl: Duration) -> Result<AuthSession, DbError> {
    let token = new_token();
    let created_at = now_ms();
    let expires_at = created_at + ttl.as_millis() as i64;
    let sess = AuthSession {
        token,
        user_id: user_id.to_string(),
        expires_at,
        created_at,
    };
    with_db(|conn| {
        // Keep the session table bounded: an expired token used to be deleted
        // only when a request presented it, so every login left a row behind
        // for the whole TTL (7 days) and never-presented tokens stayed
        // forever. Drop the expired rows whenever a new session is created.
        conn.execute(
            "DELETE FROM auth_sessions WHERE expires_at <= ?1",
            params![created_at],
        )?;
        conn.execute(
            "INSERT INTO auth_sessions (token, user_id, expires_at, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![sess.token, sess.user_id, sess.expires_at, sess.created_at],
        )?;
        Ok(())
    })?;
    Ok(sess)
}

/// Checks whether a token exists and has not expired.
pub fn validate_auth_session(token: &str) -> Result<(User, AuthSession), DbError> {
    with_db(|conn| {
        if token.is_empty() {
            return Err(DbError::InvalidCreds);
        }

        let row = conn
            .query_row(
                "SELECT s.token, s.user_id, s.expires_at, s.created_at, u.id, u.username, u.active_workspace_id, u.starred_models, u.created_at
                 FROM auth_sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.token = ?1",
                params![token],
                |row| {
                    Ok((
                        AuthSession {
                            token: row.get(0)?,
                            user_id: row.get(1)?,
                            expires_at: row.get(2)?,
                            created_at: row.get(3)?,
                        },
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, i64>(8)?,
                    ))
                },
            )
            .optional()?;
        let Some((sess, id, username, active_workspace_id, starred, created_at)) = row else {
            return Err(DbError::InvalidCreds);
        };

        if now_ms() > sess.expires_at {
            let _ = conn.execute("DELETE FROM auth_sessions WHERE token = ?1", params![token]);
            return Err(DbError::InvalidCreds);
        }
        let user = User {
            id,
            username,
            active_workspace_id,
            starred_models: decode_starred_models(&starred),
            created_at,
        };
        Ok((user, sess))
    })
}

/// Returns the account created first (the Thunderhead owner), if any.
///
/// The private Telegram bot has no login of its own: it acts as the owner's
/// account, which in a single-user deployment is the first registered user.
pub fn first_user() -> Result<Option<User>, DbError> {
    with_db(|conn| {
        let row = conn
            .query_row(
                "SELECT id, username, active_workspace_id, starred_models, created_at FROM users ORDER BY created_at ASC, rowid ASC LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(|(id, username, active_workspace_id, starred, created_at)| User {
            id,
            username,
            active_workspace_id,
            starred_models: decode_starred_models(&starred),
            created_at,
        }))
    })
}

/// Returns the account of the most recent UI login (the newest auth session):
/// the account the person last used in the UI — the Telegram bot acts as it
/// when no account is configured.
pub fn latest_login_user() -> Result<Option<User>, DbError> {
    with_db(|conn| {
        let row = conn
            .query_row(
                "SELECT u.id, u.username, u.active_workspace_id, u.starred_models, u.created_at                  FROM auth_sessions a JOIN users u ON u.id = a.user_id                  ORDER BY a.created_at DESC, a.rowid DESC LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(|(id, username, active_workspace_id, starred, created_at)| User {
            id,
            username,
            active_workspace_id,
            starred_models: decode_starred_models(&starred),
            created_at,
        }))
    })
}

/// Returns one account by id (the Telegram bot's configured account, or the
/// owner of a settings change).
pub fn get_user_by_id(user_id: &str) -> Result<Option<User>, DbError> {
    with_db(|conn| {
        let row = conn
            .query_row(
                "SELECT id, username, active_workspace_id, starred_models, created_at FROM users WHERE id = ?1",
                params![user_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.map(|(id, username, active_workspace_id, starred, created_at)| User {
            id,
            username,
            active_workspace_id,
            starred_models: decode_starred_models(&starred),
            created_at,
        }))
    })
}

/// Revokes a session token.
pub fn delete_auth_session(token: &str) -> Result<(), DbError> {
    with_db(|conn| {
        conn.execute("DELETE FROM auth_sessions WHERE token = ?1", params![token])?;
        Ok(())
    })
}

/// Persists the user's last selected workspace ID.
pub fn set_active_workspace(user_id: &str, workspace_id: &str) -> Result<(), DbError> {
    with_db(|conn| {
        conn.execute(
            "UPDATE users SET active_workspace_id = ?1 WHERE id = ?2",
            params![workspace_id, user_id],
        )?;
        Ok(())
    })
}

/// Trims, de-duplicates and bounds the starred model keys
/// (`"<provider>/<model id>"`). An empty list clears the stars.
pub fn normalize_starred_models(models: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(models.len());
    for m in models {
        let m = m.trim();
        if m.is_empty() || m.len() > MAX_STARRED_KEY_LEN {
            continue;
        }
        if out.iter().any(|e| e == m) {
            continue;
        }
        out.push(m.to_string());
        if out.len() >= MAX_STARRED_MODELS {
            break;
        }
    }
    out
}

/// Parses the JSON array stored in `users.starred_models`. Missing or invalid
/// data yields no starred models instead of an error, so a damaged preference
/// can never block login.
fn decode_starred_models(raw: &str) -> Vec<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    match serde_json::from_str::<Option<Vec<String>>>(raw) {
        Ok(Some(models)) => normalize_starred_models(&models),
        _ => Vec::new(),
    }
}

/// Persists the user's starred model keys (replaces the list).
pub fn set_starred_models(user_id: &str, models: &[String]) -> Result<(), DbError> {
    let normalized = normalize_starred_models(models);
    // Go marshals a nil slice as `null`.
    let encoded = if normalized.is_empty() {
        "null".to_string()
    } else {
        serde_json::to_string(&normalized)?
    };
    with_db(|conn| {
        conn.execute(
            "UPDATE users SET starred_models = ?1 WHERE id = ?2",
            params![encoded, user_id],
        )?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

fn scan_session(row: &Row<'_>) -> rusqlite::Result<WorkspaceSession> {
    Ok(WorkspaceSession {
        id: row.get(0)?,
        ip: row.get(1)?,
        name: row.get(2)?,
        selected: row.get::<_, i64>(3)? != 0,
        maximized: row.get::<_, i64>(4)? != 0,
    })
}

fn scan_task(row: &Row<'_>) -> rusqlite::Result<WorkspaceTask> {
    Ok(WorkspaceTask {
        id: row.get(0)?,
        session_id: row.get(1)?,
        session_ip: row.get(2)?,
        status: row.get(3)?,
        message: row.get(4)?,
        model: row.get(5)?,
        thinking_level: row.get(6)?,
        execution_engine: row.get(7)?,
        execution_engine_version: row.get(8)?,
        sequence_number: row.get(9)?,
        created_at: row.get(10)?,
        completed_at: row.get(11)?,
        feedback: row.get(12)?,
        source: row.get(13)?,
    })
}

/// Returns all workspaces (with sessions & tasks) for a user, ensuring
/// Default exists.
pub fn list_workspaces(user_id: &str) -> Result<Vec<WorkspaceWithState>, DbError> {
    with_db(|conn| {
        let mut workspaces: Vec<WorkspaceWithState> = {
            let mut stmt = conn.prepare(
                "SELECT id, name, is_default, fps, token_usage, network_usage, created_at, updated_at, selection
                 FROM workspaces
                 WHERE user_id = ?1
                 ORDER BY is_default DESC, created_at ASC",
            )?;
            let rows = stmt.query_map(params![user_id], |row| {
                let is_def: i64 = row.get(2)?;
                let selection: String = row.get(8)?;
                let mut fps: i32 = row.get(3)?;
                if fps <= 0 {
                    fps = 15;
                }
                Ok(WorkspaceWithState {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    is_default: is_def != 0,
                    fps,
                    token_usage: row.get(4)?,
                    network_usage: row.get(5)?,
                    created_at: row.get(6)?,
                    updated_at: row.get(7)?,
                    sessions: Vec::new(),
                    tasks: Vec::new(),
                    selection: decode_workspace_selection(&selection),
                })
            })?;
            let mut out = Vec::new();
            for ws in rows {
                out.push(ws?);
            }
            out
        };

        // Ensure Default workspace always exists
        if workspaces.is_empty() {
            let now = now_ms();
            let ws = WorkspaceWithState {
                id: new_id("ws"),
                name: "Default".to_string(),
                is_default: true,
                fps: 15,
                token_usage: 0,
                network_usage: 0,
                created_at: now,
                updated_at: now,
                sessions: Vec::new(),
                tasks: Vec::new(),
                selection: None,
            };
            conn.execute(
                "INSERT INTO workspaces (id, user_id, name, is_default, fps, token_usage, network_usage, created_at, updated_at) VALUES (?1, ?2, 'Default', 1, 15, 0, 0, ?3, ?4)",
                params![ws.id, user_id, now, now],
            )?;
            workspaces.push(ws);
        }

        // The Default workspace is a scratch space: when the user logs in,
        // clear finished tasks (completed, broken, canceled) and keep only
        // tasks that are still queued or in progress.
        for ws in &workspaces {
            if !ws.is_default {
                continue;
            }
            conn.execute(
                "DELETE FROM workspace_tasks WHERE workspace_id = ?1 AND status NOT IN (?2, ?3)",
                params![
                    ws.id,
                    WORKSPACE_TASK_STATUS_QUEUED,
                    WORKSPACE_TASK_STATUS_IN_PROGRESS
                ],
            )?;
            break;
        }

        for ws in workspaces.iter_mut() {
            {
                let mut stmt = conn.prepare(
                    "SELECT id, ip, name, selected, maximized
                     FROM workspace_sessions
                     WHERE workspace_id = ?1
                     ORDER BY sort_order ASC",
                )?;
                let rows = stmt.query_map(params![ws.id], scan_session)?;
                for s in rows {
                    ws.sessions.push(s?);
                }
            }
            {
                let mut stmt = conn.prepare(
                    "SELECT id, session_id, session_ip, status, message, model, thinking_level, execution_engine, execution_engine_version, sequence_number, created_at, completed_at, feedback, source
                     FROM workspace_tasks
                     WHERE workspace_id = ?1
                     ORDER BY sequence_number ASC, created_at ASC",
                )?;
                let rows = stmt.query_map(params![ws.id], scan_task)?;
                for t in rows {
                    ws.tasks.push(t?);
                }
            }
        }

        Ok(workspaces)
    })
}

/// Creates a new workspace for a user.
pub fn create_workspace(user_id: &str, name: &str) -> Result<WorkspaceWithState, DbError> {
    let name = name.trim();
    with_db(|conn| {
        if name.is_empty() {
            return Err(DbError::WorkspaceNameRequired);
        }
        let now = now_ms();
        let ws = WorkspaceWithState {
            id: new_id("ws"),
            name: name.to_string(),
            is_default: false,
            fps: 15,
            token_usage: 0,
            network_usage: 0,
            created_at: now,
            updated_at: now,
            sessions: Vec::new(),
            tasks: Vec::new(),
            selection: None,
        };
        conn.execute(
            "INSERT INTO workspaces (id, user_id, name, is_default, fps, token_usage, network_usage, created_at, updated_at) VALUES (?1, ?2, ?3, 0, 15, 0, 0, ?4, ?5)",
            params![ws.id, user_id, ws.name, now, now],
        )?;
        Ok(ws)
    })
}

/// Renames a workspace owned by `user_id`.
pub fn rename_workspace(user_id: &str, workspace_id: &str, name: &str) -> Result<(), DbError> {
    let name = name.trim();
    with_db(|conn| {
        if name.is_empty() {
            return Err(DbError::WorkspaceNameRequired);
        }
        let n = conn.execute(
            "UPDATE workspaces SET name = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4",
            params![name, now_ms(), workspace_id, user_id],
        )?;
        if n == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    })
}

/// Deletes a non-default workspace owned by `user_id`.
pub fn delete_workspace(user_id: &str, workspace_id: &str) -> Result<(), DbError> {
    with_db(|conn| {
        let is_def: Option<i64> = conn
            .query_row(
                "SELECT is_default FROM workspaces WHERE id = ?1 AND user_id = ?2",
                params![workspace_id, user_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(is_def) = is_def else {
            return Err(DbError::NotFound);
        };
        if is_def != 0 {
            return Err(DbError::CannotDeleteLast);
        }
        conn.execute(
            "DELETE FROM workspaces WHERE id = ?1 AND user_id = ?2",
            params![workspace_id, user_id],
        )?;
        Ok(())
    })
}

/// Atomically replaces the sessions, tasks, and workspace metrics/settings.
pub fn save_workspace_state(
    user_id: &str,
    workspace_id: &str,
    sessions: &[WorkspaceSession],
    tasks: &[WorkspaceTask],
    fps: i32,
    token_usage: i64,
    network_usage: i64,
) -> Result<(), DbError> {
    let fps = if fps <= 0 { 15 } else { fps };

    with_db_mut(|conn| {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM workspaces WHERE id = ?1 AND user_id = ?2",
                params![workspace_id, user_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DbError::NotFound);
        }

        let tx = conn.transaction()?;

        tx.execute(
            "DELETE FROM workspace_sessions WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        for (idx, s) in sessions.iter().enumerate() {
            let sel: i64 = if s.selected { 1 } else { 0 };
            let max: i64 = if s.maximized { 1 } else { 0 };
            tx.execute(
                "INSERT INTO workspace_sessions (id, workspace_id, ip, name, selected, maximized, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![s.id, workspace_id, s.ip, s.name, sel, max, idx as i64],
            )?;
        }

        tx.execute(
            "DELETE FROM workspace_tasks WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        for t in tasks {
            tx.execute(
                "INSERT OR REPLACE INTO workspace_tasks
                 (id, workspace_id, session_id, session_ip, status, message, model, thinking_level, execution_engine, execution_engine_version, sequence_number, created_at, completed_at, feedback, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    t.id,
                    workspace_id,
                    t.session_id,
                    t.session_ip,
                    t.status,
                    t.message,
                    t.model,
                    t.thinking_level,
                    t.execution_engine,
                    t.execution_engine_version,
                    t.sequence_number,
                    t.created_at,
                    t.completed_at,
                    t.feedback,
                    t.source
                ],
            )?;
        }

        tx.execute(
            "UPDATE workspaces SET fps = ?1, token_usage = ?2, network_usage = ?3, updated_at = ?4 WHERE id = ?5",
            params![fps, token_usage, network_usage, now_ms(), workspace_id],
        )?;

        tx.commit()?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

/// Lists the `inventory_servers` columns in scan order.
const INVENTORY_COLUMNS: &str =
    "id, name, ip, description, created_at, updated_at, is_disposable, container_id, desktop";

fn scan_inventory(row: &Row<'_>) -> rusqlite::Result<InventoryServer> {
    Ok(InventoryServer {
        id: row.get(0)?,
        name: row.get(1)?,
        ip: row.get(2)?,
        description: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        is_disposable: row.get::<_, i64>(6)? != 0,
        container_id: row.get(7)?,
        desktop: row.get(8)?,
    })
}

/// Removes the rows of disposable containers that no longer exist (purged by
/// a docker-controller restart): their address is handed to the next
/// container, so a stale row would show somebody else's desktop. With no ids
/// every disposable row goes.
pub fn delete_missing_disposable_inventory_servers(ids: &[String]) -> Result<i64, DbError> {
    with_db(|conn| {
        if ids.is_empty() {
            let n = conn.execute("DELETE FROM inventory_servers WHERE is_disposable = 1", [])?;
            return Ok(n as i64);
        }
        let placeholders = vec!["?"; ids.len()].join(",");
        let q = format!(
            "DELETE FROM inventory_servers WHERE is_disposable = 1 AND container_id NOT IN ({placeholders})"
        );
        let n = conn.execute(&q, params_from_iter(ids.iter().map(|s| s.as_str())))?;
        Ok(n as i64)
    })
}

/// Returns all inventory servers for `user_id`.
pub fn list_inventory(user_id: &str) -> Result<Vec<InventoryServer>, DbError> {
    with_db(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT {INVENTORY_COLUMNS}
             FROM inventory_servers
             WHERE user_id = ?1
             ORDER BY created_at DESC"
        ))?;
        let rows = stmt.query_map(params![user_id], scan_inventory)?;
        let mut servers = Vec::new();
        for s in rows {
            servers.push(s?);
        }
        Ok(servers)
    })
}

/// Adds a server to the user's inventory.
pub fn create_inventory_server(
    user_id: &str,
    name: &str,
    ip: &str,
    description: &str,
) -> Result<InventoryServer, DbError> {
    let name = name.trim();
    let ip = ip.trim();
    let description = description.trim();
    with_db(|conn| {
        if ip.is_empty() {
            return Err(DbError::ServerIpRequired);
        }
        let name = if name.is_empty() { ip } else { name };
        let now = now_ms();
        let s = InventoryServer {
            id: new_id("srv"),
            name: name.to_string(),
            ip: ip.to_string(),
            description: description.to_string(),
            created_at: now,
            updated_at: now,
            is_disposable: false,
            container_id: String::new(),
            desktop: String::new(),
        };
        conn.execute(
            "INSERT INTO inventory_servers (id, user_id, name, ip, description, created_at, updated_at, is_disposable, container_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, '')",
            params![s.id, user_id, s.name, s.ip, s.description, s.created_at, s.updated_at],
        )?;
        Ok(s)
    })
}

/// Adds an inventory row backed by a disposable Docker container. The
/// container must already exist; `container_id` is what is destroyed when the
/// row is deleted.
pub fn create_disposable_inventory_server(
    user_id: &str,
    name: &str,
    ip: &str,
    description: &str,
    container_id: &str,
    desktop: &str,
) -> Result<InventoryServer, DbError> {
    let now = now_ms();
    let s = InventoryServer {
        id: new_id("dsp"),
        name: name.trim().to_string(),
        ip: ip.trim().to_string(),
        description: description.trim().to_string(),
        created_at: now,
        updated_at: now,
        is_disposable: true,
        container_id: container_id.trim().to_string(),
        desktop: desktop.trim().to_string(),
    };
    with_db(|conn| {
        conn.execute(
            "INSERT INTO inventory_servers (id, user_id, name, ip, description, created_at, updated_at, is_disposable, container_id, desktop)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9)",
            params![
                s.id,
                user_id,
                s.name,
                s.ip,
                s.description,
                s.created_at,
                s.updated_at,
                s.container_id,
                s.desktop
            ],
        )?;
        Ok(())
    })?;
    Ok(s)
}

/// Returns one inventory server owned by `user_id`.
pub fn get_inventory_server(user_id: &str, id: &str) -> Result<InventoryServer, DbError> {
    with_db(|conn| {
        let s = conn
            .query_row(
                &format!(
                    "SELECT {INVENTORY_COLUMNS}
                     FROM inventory_servers WHERE id = ?1 AND user_id = ?2"
                ),
                params![id, user_id],
                scan_inventory,
            )
            .optional()?;
        s.ok_or(DbError::NotFound)
    })
}

/// Updates an existing inventory server owned by `user_id`.
pub fn update_inventory_server(
    user_id: &str,
    id: &str,
    name: &str,
    ip: &str,
    description: &str,
) -> Result<InventoryServer, DbError> {
    let name = name.trim();
    let ip = ip.trim();
    let description = description.trim();
    with_db(|conn| {
        if ip.is_empty() {
            return Err(DbError::ServerIpRequired);
        }
        let name = if name.is_empty() { ip } else { name };
        let n = conn.execute(
            "UPDATE inventory_servers
             SET name = ?1, ip = ?2, description = ?3, updated_at = ?4
             WHERE id = ?5 AND user_id = ?6",
            params![name, ip, description, now_ms(), id, user_id],
        )?;
        if n == 0 {
            return Err(DbError::NotFound);
        }
        let s = conn.query_row(
            &format!(
                "SELECT {INVENTORY_COLUMNS}
                 FROM inventory_servers WHERE id = ?1 AND user_id = ?2"
            ),
            params![id, user_id],
            scan_inventory,
        )?;
        Ok(s)
    })
}

/// Removes every disposable inventory row. Called at startup: the
/// docker-controller purges the containers themselves, so the rows would only
/// point at servers that no longer exist.
pub fn delete_all_disposable_servers() -> Result<i64, DbError> {
    with_db(|conn| {
        let n = conn.execute("DELETE FROM inventory_servers WHERE is_disposable = 1", [])?;
        Ok(n as i64)
    })
}

/// Deletes an inventory server owned by `user_id`.
pub fn delete_inventory_server(user_id: &str, id: &str) -> Result<(), DbError> {
    with_db(|conn| {
        let n = conn.execute(
            "DELETE FROM inventory_servers WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
        )?;
        if n == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    struct TempDir {
        path: std::path::PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            use std::sync::atomic::{AtomicU32, Ordering};
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "th-db-test-{}-{}-{}-{}",
                std::process::id(),
                tag,
                n,
                nanos
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempDir { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn init_temp(tag: &str) -> TempDir {
        let dir = TempDir::new(tag);
        init_db(dir.path.join("test.db")).expect("InitDB failed");
        dir
    }

    #[test]
    fn persistence_and_auth() {
        let _g = lock();
        let _dir = init_temp("auth");

        // Register user (salted bcrypt) + Default workspace
        let user = register_user("alice", "secret123").expect("RegisterUser failed");
        assert_eq!(user.username, "alice");
        assert!(user.id.starts_with("usr_"));
        assert_eq!(user.id.len(), 4 + 24);

        // Duplicate registration must fail
        assert!(matches!(
            register_user("alice", "otherpass"),
            Err(DbError::UserExists)
        ));
        // Username uniqueness is case-insensitive (COLLATE NOCASE).
        assert!(matches!(register_user("ALICE", "otherpass"), Err(DbError::UserExists)));

        // Wrong password must fail
        assert!(matches!(
            authenticate_user("alice", "wrongpass"),
            Err(DbError::InvalidCreds)
        ));
        // Unknown user must fail
        assert!(matches!(
            authenticate_user("nobody", "secret123"),
            Err(DbError::InvalidCreds)
        ));

        // Correct password must succeed
        let authed = authenticate_user("alice", "secret123").expect("AuthenticateUser failed");
        assert_eq!(authed.id, user.id);

        // Validation rules
        assert!(matches!(register_user("a", "secret123"), Err(DbError::InvalidUsername)));
        assert!(matches!(register_user("bob", "123"), Err(DbError::InvalidPassword)));

        // Auth session 7-day persistence
        let sess = create_auth_session(&user.id, SESSION_TTL).expect("CreateAuthSession failed");
        let (u2, s2) = validate_auth_session(&sess.token).expect("ValidateAuthSession failed");
        assert_eq!(u2.id, user.id);
        assert_eq!(s2.token, sess.token);
        assert!(s2.expires_at > now_ms());
        assert_eq!(s2.expires_at - s2.created_at, 7 * 24 * 3600 * 1000);

        // Default workspace exists
        let workspaces = list_workspaces(&user.id).expect("ListWorkspaces failed");
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].name, "Default");
        assert!(workspaces[0].is_default);
        assert_eq!(workspaces[0].fps, 15);

        // Save workspace state (sessions + tasks + fps + token/network usage)
        let ws_id = workspaces[0].id.clone();
        save_workspace_state(
            &user.id,
            &ws_id,
            &[WorkspaceSession {
                id: "s1".to_string(),
                ip: "127.0.0.1".to_string(),
                name: "Session: 127.0.0.1".to_string(),
                selected: true,
                maximized: false,
            }],
            &[WorkspaceTask {
                id: "t1".to_string(),
                session_id: "s1".to_string(),
                session_ip: "127.0.0.1".to_string(),
                source: "telegram".to_string(),
                status: "in-progress".to_string(),
                message: "do stuff".to_string(),
                sequence_number: 1,
                ..Default::default()
            }],
            15,
            4200,
            1048576,
        )
        .expect("SaveWorkspaceState failed");
        set_active_workspace(&user.id, &ws_id).expect("SetActiveWorkspace failed");

        let workspaces = list_workspaces(&user.id).expect("ListWorkspaces failed");
        let ws = &workspaces[0];
        assert_eq!(ws.sessions.len(), 1);
        assert_eq!(ws.tasks.len(), 1);
        assert_eq!(ws.fps, 15);
        assert_eq!(ws.token_usage, 4200);
        assert_eq!(ws.network_usage, 1048576);
        assert!(ws.sessions[0].selected);
        assert_eq!(ws.tasks[0].message, "do stuff");
        assert_eq!(ws.tasks[0].session_id, "s1");
        assert_eq!(ws.tasks[0].source, "telegram", "the task's source round-trips");

        // active_workspace_id is persisted and returned by AuthenticateUser.
        let authed = authenticate_user("alice", "secret123").unwrap();
        assert_eq!(authed.active_workspace_id, ws_id);

        // Create and delete second workspace
        let ws2 = create_workspace(&user.id, "Prod").expect("CreateWorkspace failed");
        assert_eq!(ws2.name, "Prod");
        assert!(!ws2.is_default);
        assert_eq!(ws2.fps, 15);
        assert!(matches!(
            delete_workspace(&user.id, &ws_id),
            Err(DbError::CannotDeleteLast)
        ));
        rename_workspace(&user.id, &ws2.id, "Production").expect("RenameWorkspace failed");
        assert!(matches!(
            rename_workspace(&user.id, &ws2.id, "   "),
            Err(DbError::WorkspaceNameRequired)
        ));
        assert!(matches!(
            rename_workspace(&user.id, "ws_missing", "x"),
            Err(DbError::NotFound)
        ));
        let workspaces = list_workspaces(&user.id).unwrap();
        assert_eq!(workspaces[1].name, "Production");
        delete_workspace(&user.id, &ws2.id).expect("DeleteWorkspace failed");
        assert!(matches!(
            delete_workspace(&user.id, &ws2.id),
            Err(DbError::NotFound)
        ));

        // Inventory CRUD
        let srv = create_inventory_server(&user.id, "Dev Box", "10.0.0.5", "Ubuntu X11")
            .expect("CreateInventoryServer failed");
        assert!(srv.id.starts_with("srv_"));
        assert!(!srv.is_disposable);
        let list = list_inventory(&user.id).expect("ListInventory failed");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].ip, "10.0.0.5");
        assert_eq!(list[0].description, "Ubuntu X11");
        let updated = update_inventory_server(&user.id, &srv.id, "", "10.0.0.6", "new")
            .expect("UpdateInventoryServer failed");
        assert_eq!(updated.name, "10.0.0.6");
        assert_eq!(updated.ip, "10.0.0.6");
        assert!(matches!(
            create_inventory_server(&user.id, "x", "  ", ""),
            Err(DbError::ServerIpRequired)
        ));
        delete_inventory_server(&user.id, &srv.id).expect("DeleteInventoryServer failed");
        assert!(matches!(
            delete_inventory_server(&user.id, &srv.id),
            Err(DbError::NotFound)
        ));

        // Logout
        delete_auth_session(&sess.token).expect("DeleteAuthSession failed");
        assert!(validate_auth_session(&sess.token).is_err());
        assert!(matches!(validate_auth_session(""), Err(DbError::InvalidCreds)));
    }

    #[test]
    fn list_workspaces_clears_finished_default_tasks() {
        let _g = lock();
        let _dir = init_temp("cleartasks");

        let user = register_user("carol", "secret123").expect("RegisterUser failed");
        let workspaces = list_workspaces(&user.id).expect("ListWorkspaces failed");
        assert_eq!(workspaces.len(), 1);
        let ws_id = workspaces[0].id.clone();

        save_workspace_state(
            &user.id,
            &ws_id,
            &[],
            &[
                WorkspaceTask { id: "queued".into(), status: "in-the-queue".into(), message: "queued".into(), ..Default::default() },
                WorkspaceTask { id: "running".into(), status: "in-progress".into(), message: "running".into(), ..Default::default() },
                WorkspaceTask { id: "done".into(), status: "completed".into(), message: "done".into(), ..Default::default() },
                WorkspaceTask { id: "failed".into(), status: "broken".into(), message: "failed".into(), ..Default::default() },
                WorkspaceTask { id: "canceled".into(), status: "canceled".into(), message: "canceled".into(), ..Default::default() },
            ],
            5,
            0,
            0,
        )
        .expect("SaveWorkspaceState failed");

        let workspaces = list_workspaces(&user.id).expect("ListWorkspaces failed");
        let tasks = &workspaces[0].tasks;
        assert_eq!(tasks.len(), 2, "expected queued and in-progress tasks to survive, got {tasks:?}");
        for task in tasks {
            assert!(
                task.status == "in-the-queue" || task.status == "in-progress",
                "expected only queued/in-progress tasks, got {task:?}"
            );
        }
        assert_eq!(workspaces[0].fps, 5);
    }

    #[test]
    fn disposable_inventory() {
        let _g = lock();
        let _dir = init_temp("disposable");

        let user = register_user("alice", "secret123").expect("RegisterUser failed");
        let other = register_user("bob", "secret123").expect("RegisterUser failed");

        let plain = create_inventory_server(&user.id, "host", "10.0.0.1", "")
            .expect("CreateInventoryServer failed");
        assert!(!plain.is_disposable);
        assert_eq!(plain.container_id, "");

        let disp = create_disposable_inventory_server(
            &user.id,
            "disposable-abc",
            "172.18.0.5",
            "temp",
            "container-1",
            "kde",
        )
        .expect("CreateDisposableInventoryServer failed");
        assert!(disp.is_disposable);
        assert_eq!(disp.container_id, "container-1");
        assert_eq!(disp.ip, "172.18.0.5");
        assert_eq!(disp.desktop, "kde");
        assert!(disp.id.starts_with("dsp_"));

        let got = get_inventory_server(&user.id, &disp.id).expect("GetInventoryServer failed");
        assert!(got.is_disposable);
        assert_eq!(got.container_id, "container-1");
        assert_eq!(got.desktop, "kde");
        assert!(matches!(
            get_inventory_server(&other.id, &disp.id),
            Err(DbError::NotFound)
        ));

        let all = list_inventory(&user.id).expect("ListInventory failed");
        assert_eq!(all.len(), 2);
        for s in &all {
            if s.id == disp.id {
                assert!(s.is_disposable, "list must report the row as disposable: {s:?}");
            }
            if s.id == plain.id {
                assert!(!s.is_disposable, "list must not report a regular server as disposable: {s:?}");
            }
        }

        // Another user's update/delete does not touch the row.
        assert!(matches!(
            update_inventory_server(&other.id, &disp.id, "x", "1.2.3.4", ""),
            Err(DbError::NotFound)
        ));
        assert!(matches!(
            delete_inventory_server(&other.id, &disp.id),
            Err(DbError::NotFound)
        ));

        delete_inventory_server(&user.id, &disp.id).expect("DeleteInventoryServer failed");
        assert!(matches!(
            get_inventory_server(&user.id, &disp.id),
            Err(DbError::NotFound)
        ));

        // Disposable cleanup by container id.
        let d1 = create_disposable_inventory_server(&user.id, "a", "172.18.0.6", "", "c1", "").unwrap();
        let _d2 = create_disposable_inventory_server(&user.id, "b", "172.18.0.7", "", "c2", "").unwrap();
        // Only c2 still exists: c1's row goes, the plain server stays.
        let removed =
            delete_missing_disposable_inventory_servers(&["c2".to_string()]).unwrap();
        assert_eq!(removed, 1);
        assert!(matches!(get_inventory_server(&user.id, &d1.id), Err(DbError::NotFound)));
        let remaining = list_inventory(&user.id).unwrap();
        assert_eq!(remaining.len(), 2); // plain + d2
        assert!(remaining.iter().any(|s| s.id == plain.id));

        // With no ids every disposable row goes.
        let removed = delete_missing_disposable_inventory_servers(&[]).unwrap();
        assert_eq!(removed, 1);
        let remaining = list_inventory(&user.id).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, plain.id);

        // DeleteAllDisposableServers removes remaining disposable rows.
        create_disposable_inventory_server(&user.id, "x", "172.18.0.8", "", "c3", "").unwrap();
        assert_eq!(delete_all_disposable_servers().unwrap(), 1);
        assert_eq!(delete_all_disposable_servers().unwrap(), 0);
    }

    // A database created before the disposable columns existed must be upgraded.
    #[test]
    fn inventory_migration_from_old_schema() {
        let _g = lock();
        let dir = TempDir::new("migration");
        let path = dir.path.join("old.db");
        {
            let conn = Connection::open(&path).expect("open");
            let old_schema = r#"
                CREATE TABLE users (
                    id TEXT PRIMARY KEY,
                    username TEXT UNIQUE NOT NULL COLLATE NOCASE,
                    password_hash TEXT NOT NULL,
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE inventory_servers (
                    id TEXT PRIMARY KEY,
                    user_id TEXT NOT NULL,
                    name TEXT NOT NULL,
                    ip TEXT NOT NULL,
                    description TEXT NOT NULL DEFAULT '',
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
                );
                INSERT INTO users (id, username, password_hash, created_at) VALUES ('u1', 'alice', 'x', 1);
                INSERT INTO inventory_servers (id, user_id, name, ip, description, created_at, updated_at)
                    VALUES ('srv1', 'u1', 'host', '10.0.0.1', '', 1, 1);
            "#;
            conn.execute_batch(old_schema).expect("create old schema");
        }

        init_db(&path).expect("InitDB on old database failed");
        let servers = list_inventory("u1").expect("ListInventory failed");
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].id, "srv1");
        assert!(!servers[0].is_disposable);
        assert_eq!(servers[0].container_id, "");
        assert_eq!(servers[0].desktop, "");
    }

    #[test]
    fn workspace_selection_roundtrip() {
        let _g = lock();
        let _dir = init_temp("selection");
        let user = register_user("dave", "secret123").unwrap();
        let ws = list_workspaces(&user.id).unwrap().remove(0);

        // No selection yet.
        assert!(ws.selection.is_none());

        let sel = WorkspaceSelection {
            model: Some(ModelSelection {
                model_id: "gpt-4o".to_string(),
                provider: "openai".to_string(),
                thinking_level: "high".to_string(),
            }),
            engine: Some(EngineSelection {
                name: "concept-space".to_string(),
                version: "v1".to_string(),
            }),
        };
        set_workspace_selection(&user.id, &ws.id, &sel).unwrap();
        let ws2 = list_workspaces(&user.id).unwrap().remove(0);
        assert_eq!(ws2.selection, Some(sel.clone()));

        // Only an engine selected is a valid selection.
        let sel2 = WorkspaceSelection {
            model: None,
            engine: Some(EngineSelection { name: "concept-space".into(), version: "v1".into() }),
        };
        set_workspace_selection(&user.id, &ws.id, &sel2).unwrap();
        let ws3 = list_workspaces(&user.id).unwrap().remove(0);
        assert_eq!(ws3.selection, Some(sel2));

        // Empty selection clears it.
        set_workspace_selection(&user.id, &ws.id, &WorkspaceSelection::default()).unwrap();
        assert!(list_workspaces(&user.id).unwrap()[0].selection.is_none());

        // Unknown workspace is NotFound.
        assert!(matches!(
            set_workspace_selection(&user.id, "ws_missing", &sel),
            Err(DbError::NotFound)
        ));

        // JSON shape matches Go's field names.
        let json = serde_json::to_string(&sel).unwrap();
        assert_eq!(
            json,
            r#"{"model":{"modelId":"gpt-4o","provider":"openai","thinkingLevel":"high"},"engine":{"name":"concept-space","version":"v1"}}"#
        );
        assert_eq!(serde_json::to_string(&WorkspaceSelection::default()).unwrap(), "{}");
    }

    #[test]
    fn starred_models_normalize_and_persist() {
        let _g = lock();
        let _dir = init_temp("starred");
        let user = register_user("erin", "secret123").unwrap();

        let raw = vec![
            " openai/gpt-4o ".to_string(),
            "".to_string(),
            "openai/gpt-4o".to_string(),
            "x".repeat(201),
            "zai/glm-5.3".to_string(),
        ];
        let normalized = normalize_starred_models(&raw);
        assert_eq!(normalized, vec!["openai/gpt-4o", "zai/glm-5.3"]);

        set_starred_models(&user.id, &raw).unwrap();
        // Stored as a JSON array.
        with_db(|conn| {
            let stored: String = conn.query_row(
                "SELECT starred_models FROM users WHERE id = ?1",
                params![user.id],
                |r| r.get(0),
            )?;
            assert_eq!(stored, r#"["openai/gpt-4o","zai/glm-5.3"]"#);
            Ok(())
        })
        .unwrap();
        let authed = authenticate_user("erin", "secret123").unwrap();
        assert_eq!(authed.starred_models, vec!["openai/gpt-4o", "zai/glm-5.3"]);

        // Clearing stores "null" like Go's json.Marshal(nil slice) and decodes back to empty.
        set_starred_models(&user.id, &[]).unwrap();
        with_db(|conn| {
            let stored: String = conn.query_row(
                "SELECT starred_models FROM users WHERE id = ?1",
                params![user.id],
                |r| r.get(0),
            )?;
            assert_eq!(stored, "null");
            Ok(())
        })
        .unwrap();
        assert!(authenticate_user("erin", "secret123").unwrap().starred_models.is_empty());

        // Damaged preferences never block login.
        with_db(|conn| {
            conn.execute(
                "UPDATE users SET starred_models = ?1 WHERE id = ?2",
                params!["{not json", user.id],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(authenticate_user("erin", "secret123").unwrap().starred_models.is_empty());

        // Cap at 200 entries.
        let many: Vec<String> = (0..250).map(|i| format!("p/m{i}")).collect();
        assert_eq!(normalize_starred_models(&many).len(), 200);
    }

    #[test]
    fn error_when_not_initialized_or_invalid_db() {
        let _g = lock();
        // Close the global connection, then every operation reports NotInitialized.
        {
            let mut guard = db_cell().lock().unwrap();
            *guard = None;
        }
        assert!(matches!(register_user("u", "pass"), Err(DbError::NotInitialized)));
        assert!(matches!(list_workspaces("u"), Err(DbError::NotInitialized)));
        assert!(matches!(delete_auth_session("t"), Err(DbError::NotInitialized)));

        // A directory as the db path fails to open.
        let dir = TempDir::new("badpath");
        assert!(init_db(&dir.path).is_err());

        // init_db creates the parent directory.
        let nested = dir.path.join("a/b/c/thunderhead.db");
        init_db(&nested).expect("init_db nested");
        assert!(nested.exists());
    }

    #[test]
    fn auth_session_expiry_and_cleanup() {
        let _g = lock();
        let _dir = init_temp("expiry");
        let user = register_user("frank", "secret123").unwrap();

        let sess = create_auth_session(&user.id, Duration::from_secs(60)).unwrap();
        assert!(validate_auth_session(&sess.token).is_ok());

        // Force-expire the row.
        with_db(|conn| {
            conn.execute(
                "UPDATE auth_sessions SET expires_at = ?1 WHERE token = ?2",
                params![now_ms() - 1, sess.token],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            validate_auth_session(&sess.token),
            Err(DbError::InvalidCreds)
        ));
        // The expired row was deleted.
        with_db(|conn| {
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM auth_sessions WHERE token = ?1",
                params![sess.token],
                |r| r.get(0),
            )?;
            assert_eq!(n, 0);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn expired_auth_sessions_are_purged_when_a_session_is_created() {
        let _g = lock();
        let _dir = init_temp("purge");
        let user = register_user("grace", "secret123").unwrap();

        // One live session that must survive.
        let live = create_auth_session(&user.id, Duration::from_secs(600)).unwrap();
        // Two sessions that are already expired (never validated again, as
        // happens when a browser is closed after login).
        for _ in 0..2 {
            with_db(|conn| {
                conn.execute(
                    "INSERT INTO auth_sessions (token, user_id, expires_at, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![new_token(), user.id, now_ms() - 1000, now_ms() - 2000],
                )?;
                Ok(())
            })
            .unwrap();
        }

        with_db(|conn| {
            let n: i64 = conn.query_row("SELECT COUNT(*) FROM auth_sessions", [], |r| r.get(0))?;
            assert_eq!(n, 3, "2 expired + 1 live before the purge");
            Ok(())
        })
        .unwrap();

        // Creating a session reclaims the expired rows and keeps the live one.
        let fresh = create_auth_session(&user.id, Duration::from_secs(600)).unwrap();
        with_db(|conn| {
            let n: i64 = conn.query_row("SELECT COUNT(*) FROM auth_sessions", [], |r| r.get(0))?;
            assert_eq!(n, 2, "expired rows must be gone, both live sessions kept");
            Ok(())
        })
        .unwrap();
        assert!(validate_auth_session(&live.token).is_ok());
        assert!(validate_auth_session(&fresh.token).is_ok());
    }

    #[test]
    fn json_field_names_match_go_tags() {
        let user = User {
            id: "usr_1".into(),
            username: "alice".into(),
            active_workspace_id: "ws_1".into(),
            starred_models: vec!["openai/gpt-4o".into()],
            created_at: 5,
        };
        assert_eq!(
            serde_json::to_string(&user).unwrap(),
            r#"{"id":"usr_1","username":"alice","activeWorkspaceId":"ws_1","starredModels":["openai/gpt-4o"],"createdAt":5}"#
        );
        let empty_user = User { id: "u".into(), username: "a".into(), ..Default::default() };
        assert_eq!(
            serde_json::to_string(&empty_user).unwrap(),
            r#"{"id":"u","username":"a","createdAt":0}"#
        );
        let task = WorkspaceTask {
            id: "t1".into(),
            status: "in-the-queue".into(),
            message: "m".into(),
            sequence_number: 1,
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&task).unwrap(),
            r#"{"id":"t1","status":"in-the-queue","message":"m","sequenceNumber":1}"#
        );
        let srv = InventoryServer {
            id: "srv_1".into(),
            name: "n".into(),
            ip: "1.2.3.4".into(),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&srv).unwrap(),
            r#"{"id":"srv_1","name":"n","ip":"1.2.3.4","description":"","createdAt":0,"updatedAt":0,"isDisposable":false}"#
        );
    }
}
