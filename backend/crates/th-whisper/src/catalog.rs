//! The whisper.cpp model catalogue (port of `catalog.go`).
//!
//! The engine is whisper.cpp's HTTP server (`whisper-server`), started lazily
//! on a local unix socket in CPU-only, English-only mode. Models are
//! English-only (`.en`) ggml files downloaded on demand from the official
//! whisper.cpp HuggingFace repository into `<data-dir>/models/whisper`.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

/// The official whisper.cpp model repository on HuggingFace. The `.en` suffix
/// marks the English-only models: the app only transcribes English, so
/// multilingual variants are intentionally not offered.
pub const MODEL_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

/// The model used until the user picks another one. `base.en` is the fast CPU
/// default (about 5x smaller and several times faster than `small.en`, so
/// transcription keeps up with live speech); pick `small.en` or `medium.en` in
/// Settings → Voice for more accuracy at a slower pace.
pub const DEFAULT_MODEL_ID: &str = "base.en";

/// One downloadable whisper.cpp model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// The model id (`tiny.en`, `base.en`, ...).
    pub id: String,
    /// The human-readable name shown in Settings.
    pub name: String,
    /// The ggml file name once downloaded.
    pub filename: String,
    /// The file size in bytes.
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
    /// The download URL.
    pub url: String,
}

impl Model {
    /// The filename of a model once downloaded.
    pub fn file_name(&self) -> &str {
        &self.filename
    }
}

/// The English-only models offered in Settings → Voice, from
/// fastest/smallest to slowest/largest.
pub static CATALOG: LazyLock<Vec<Model>> = LazyLock::new(|| {
    let model = |id: &str, name: &str, filename: &str, size_bytes: i64| Model {
        id: id.to_string(),
        name: name.to_string(),
        filename: filename.to_string(),
        size_bytes,
        url: format!("{MODEL_BASE_URL}{filename}"),
    };
    vec![
        model("tiny.en", "Tiny (English)", "ggml-tiny.en.bin", 77704715),
        model("base.en", "Base (English)", "ggml-base.en.bin", 147964211),
        model("small.en", "Small (English)", "ggml-small.en.bin", 487614201),
        model("medium.en", "Medium (English)", "ggml-medium.en.bin", 1533774781),
    ]
});

/// Return the catalog entry with the given id.
pub fn find_model(id: &str) -> Option<&'static Model> {
    CATALOG.iter().find(|m| m.id == id)
}

/// The error returned when a model id is not in [`CATALOG`].
pub fn err_unknown_model(id: &str) -> crate::WhisperError {
    crate::WhisperError::UnknownModel(id.to_string())
}
