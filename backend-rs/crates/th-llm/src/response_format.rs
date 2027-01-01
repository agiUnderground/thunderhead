//! The `response_format` parameter for OpenAI-compatible endpoints (port of
//! `response_format.go`).
//!
//! A strict JSON schema is preferred when the caller provides one because it
//! constrains both syntax and shape. JSON object mode is the fallback: it only
//! guarantees valid JSON syntax, but that is still far more reliable than
//! parsing JSON out of free-form model output. Providers with no support send
//! nothing and rely on prompt instructions plus the tolerant JSON parsers.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::provider::ChatCompletionRequest;

/// Which native JSON output modes a provider's endpoint supports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResponseFormatSupport {
    /// The endpoint accepts `{"type":"json_object"}`.
    pub json_object: bool,
    /// The endpoint accepts a strict `json_schema` response format.
    pub json_schema: bool,
}

/// The `response_format` value sent to an OpenAI-compatible endpoint.
#[derive(Clone, Debug, PartialEq)]
pub enum ResponseFormat {
    /// `{"type":"json_schema","json_schema":{"name":"response","strict":true,"schema":{...}}}`
    JsonSchema {
        /// The schema name (always `"response"`).
        name: String,
        /// Whether strict adherence is requested (always `true`).
        strict: bool,
        /// The JSON schema object.
        schema: Map<String, Value>,
    },
    /// `{"type":"json_object"}`
    JsonObject,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// The JSON-schema response format wrapper (Go's
/// `shared.ResponseFormatJSONSchemaParam`).
#[derive(Debug, Serialize, Deserialize)]
struct JsonSchemaFormat {
    json_schema: JsonSchemaBody,
    #[serde(rename = "type", default = "json_schema_type")]
    type_: String,
}

fn json_schema_type() -> String {
    "json_schema".to_string()
}

#[derive(Debug, Serialize, Deserialize)]
struct JsonSchemaBody {
    name: String,
    strict: bool,
    schema: Map<String, Value>,
}

/// The JSON-object response format (Go's
/// `shared.ResponseFormatJSONObjectParam`).
#[derive(Debug, Serialize, Deserialize)]
struct JsonObjectFormat {
    #[serde(rename = "type", default = "json_object_type")]
    type_: String,
}

fn json_object_type() -> String {
    "json_object".to_string()
}

impl ResponseFormat {
    /// The JSON object mode (`{"type":"json_object"}`).
    pub fn json_object() -> ResponseFormat {
        ResponseFormat::JsonObject
    }

    /// A strict schema format named `"response"`.
    pub fn json_schema(schema: Map<String, Value>) -> ResponseFormat {
        ResponseFormat::JsonSchema { name: "response".to_string(), strict: true, schema }
    }

    /// The wire representation of this response format.
    pub fn to_json(&self) -> Value {
        match self {
            ResponseFormat::JsonSchema { name, strict, schema } => Value::Object({
                let mut map = Map::new();
                map.insert(
                    "json_schema".to_string(),
                    Value::Object({
                        let mut body = Map::new();
                        body.insert("name".to_string(), Value::String(name.clone()));
                        body.insert("strict".to_string(), Value::Bool(*strict));
                        body.insert("schema".to_string(), Value::Object(schema.clone()));
                        body
                    }),
                );
                map.insert("type".to_string(), Value::String("json_schema".to_string()));
                map
            }),
            ResponseFormat::JsonObject => Value::Object({
                let mut map = Map::new();
                map.insert("type".to_string(), Value::String("json_object".to_string()));
                map
            }),
        }
    }
}

impl Serialize for ResponseFormat {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ResponseFormat::JsonSchema { name, strict, schema } => {
                JsonSchemaFormat {
                    json_schema: JsonSchemaBody {
                        name: name.clone(),
                        strict: *strict,
                        schema: schema.clone(),
                    },
                    type_: "json_schema".to_string(),
                }
                .serialize(serializer)
            }
            ResponseFormat::JsonObject => {
                JsonObjectFormat { type_: "json_object".to_string() }.serialize(serializer)
            }
        }
    }
}

/// Build the `response_format` parameter for an OpenAI-compatible endpoint.
///
/// Returns `None` when neither a supported schema nor JSON object mode applies
/// (the Go function returns an empty union, which marshals away).
pub fn openai_response_format(
    req: &ChatCompletionRequest,
    support: ResponseFormatSupport,
) -> Option<ResponseFormat> {
    if support.json_schema
        && let Some(Value::Object(schema)) = &req.json_schema
    {
        return Some(ResponseFormat::json_schema(schema.clone()));
    }
    if support.json_object && req.json_mode {
        return Some(ResponseFormat::JsonObject);
    }
    None
}

/// Reports whether `err` indicates that the endpoint rejected the
/// `response_format` parameter (for example an older model or a proxy that
/// does not implement structured output).
pub fn is_response_format_unsupported_error(err: &(dyn std::error::Error + 'static)) -> bool {
    is_response_format_unsupported_message(&err.to_string())
}

/// The message-level check behind [`is_response_format_unsupported_error`].
pub fn is_response_format_unsupported_message(msg: &str) -> bool {
    let msg = msg.to_lowercase();
    const NEEDLES: [&str; 7] = [
        "response_format",
        "response format",
        "json_schema",
        "json schema",
        "json_object",
        "json object",
        "structured output",
    ];
    NEEDLES.iter().any(|needle| msg.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LlmError;
    use serde_json::json;

    const TEST_SCHEMA: &str = r#"{"type":"object","properties":{"a":{"type":"string"}},"required":["a"],"additionalProperties":false}"#;

    fn schema_request() -> ChatCompletionRequest {
        ChatCompletionRequest {
            json_mode: true,
            json_schema: Some(serde_json::from_str(TEST_SCHEMA).expect("test schema")),
            ..Default::default()
        }
    }

    const BOTH: ResponseFormatSupport = ResponseFormatSupport { json_object: true, json_schema: true };
    const OBJECT_ONLY: ResponseFormatSupport = ResponseFormatSupport { json_object: true, json_schema: false };
    const SCHEMA_ONLY: ResponseFormatSupport = ResponseFormatSupport { json_object: false, json_schema: true };

    #[test]
    fn openai_response_format_prefers_schema() {
        let rf = openai_response_format(&schema_request(), BOTH).expect("expected json_schema response format");
        match &rf {
            ResponseFormat::JsonSchema { name, strict, schema } => {
                assert_eq!(name, "response");
                assert!(*strict, "expected strict schema");
                assert_eq!(schema.get("type"), Some(&json!("object")));
            }
            other => panic!("expected json_schema response format, got {other:?}"),
        }
        assert_ne!(rf, ResponseFormat::JsonObject);
    }

    #[test]
    fn openai_response_format_json_object() {
        let req = ChatCompletionRequest { json_mode: true, ..Default::default() };
        let rf = openai_response_format(&req, OBJECT_ONLY).expect("expected json_object response format");
        assert_eq!(rf, ResponseFormat::JsonObject);
        let value = rf.to_json();
        assert_eq!(value.get("type").and_then(Value::as_str), Some("json_object"));

        let params = json!({ "model": "test-model", "response_format": value });
        let data = serde_json::to_string(&params).expect("marshal");
        assert!(data.contains(r#""type":"json_object""#), "expected json_object in {data}");
    }

    #[test]
    fn openai_response_format_no_json_mode() {
        let rf = openai_response_format(&ChatCompletionRequest::default(), BOTH);
        assert!(rf.is_none(), "expected no response format, got {rf:?}");
    }

    #[test]
    fn openai_response_format_unsupported_provider() {
        let rf = openai_response_format(&schema_request(), ResponseFormatSupport::default());
        assert!(rf.is_none(), "expected no response format for MiniMax-style provider, got {rf:?}");
    }

    #[test]
    fn openai_response_format_schema_without_schema_support() {
        let rf = openai_response_format(&schema_request(), OBJECT_ONLY).expect("expected json_object fallback");
        assert_eq!(rf, ResponseFormat::JsonObject);
    }

    #[test]
    fn openai_response_format_anthropic_never_uses_json_object() {
        let req = ChatCompletionRequest { json_mode: true, ..Default::default() };
        let rf = openai_response_format(&req, SCHEMA_ONLY);
        assert!(rf.is_none(), "Anthropic rejects json_object, expected no response format, got {rf:?}");
    }

    #[test]
    fn is_response_format_unsupported_error() {
        for msg in [
            "400 Bad Request: response_format is not supported",
            "invalid json_object parameter",
            "json_schema is not supported by this model",
        ] {
            let err = LlmError::Api(msg.to_string());
            assert!(
                crate::response_format::is_response_format_unsupported_error(&err),
                "expected {msg:?} to be detected as unsupported"
            );
        }
        let unrelated = LlmError::Api("connection refused".to_string());
        assert!(
            !crate::response_format::is_response_format_unsupported_error(&unrelated),
            "unrelated error must not trigger the fallback"
        );
        assert!(!is_response_format_unsupported_message("connection refused"));
    }

    #[test]
    fn chat_completion_params_marshal_response_format() {
        let rf = openai_response_format(&schema_request(), BOTH).expect("response format");
        let params = json!({ "model": "test-model", "response_format": rf.to_json() });
        let got = serde_json::to_string(&params).expect("marshal");
        for want in [r#""response_format""#, r#""type":"json_schema""#, r#""strict":true"#] {
            assert!(got.contains(want), "expected {want} in {got}");
        }
    }
}
