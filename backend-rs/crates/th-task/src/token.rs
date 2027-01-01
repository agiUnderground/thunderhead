//! Token usage tracking (port of `backend/internal/token/tracker.go`).

use std::sync::atomic::{AtomicI64, Ordering};

use serde_json::json;

static TOTAL_TOKENS_USED: AtomicI64 = AtomicI64::new(0);

/// Add tokens to the total and send the update to all WebSocket clients
/// (non-blocking).
pub fn add_tokens_and_send_update(tokens: i64) {
    let current_total = TOTAL_TOKENS_USED.fetch_add(tokens, Ordering::SeqCst) + tokens;
    std::thread::spawn(move || crate::broadcast::send_token_update(current_total));
    eprintln!("Token usage updated: {current_total} (added: {tokens})");
}

/// Reset the token counter and send the update.
pub fn reset_token_counter() {
    TOTAL_TOKENS_USED.store(0, Ordering::SeqCst);
    std::thread::spawn(|| crate::broadcast::send_token_update(0));
    eprintln!("Token counter reset");
}

/// The current total tokens used.
pub fn get_total_tokens() -> i64 {
    TOTAL_TOKENS_USED.load(Ordering::SeqCst)
}

/// Create a JSON token update message (`CreateTokenUpdateJSON`).
pub fn create_token_update_json(total: i64) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&json!({"type": "tokenUpdate", "total": total}))
}
