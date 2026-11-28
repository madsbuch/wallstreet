//! Reading a statement directly through Anthropic's Messages API (one of the two
//! services in settings; OpenRouter is the default). Rust has no official Anthropic
//! SDK, so this is a plain HTTP call to `POST /v1/messages`: the file goes in as a
//! document (PDF, text) or image block, and a JSON-schema structured output comes
//! back. Shared instructions and schema live in `reader`.

use base64::Engine;
use serde_json::{json, Value};

use crate::reader::{self, FileKind, Reading};

/// The default model on Anthropic's API (spec value `statements.anthropic-model`).
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
const API_URL: &str = "https://api.anthropic.com/v1/messages";
pub const API_VERSION: &str = "2026-10-21";
/// Server-side refusal fallback (`fallbacks: "default"`).
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

/// The content block for a file.
fn file_block(file_name: &str, bytes: &[u8]) -> Result<Value, String> {
    let b64 = || base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(match reader::file_kind(file_name, bytes)? {
        FileKind::Pdf => json!({
            "type": "document", "title": file_name,
            "source": { "type": "base64", "media_type": "application/pdf", "data": b64() }
        }),
        FileKind::Image(media) => json!({ "type": "image", "source": { "type": "base64", "media_type": media, "data": b64() } }),
        FileKind::Text => json!({
            "type": "document", "title": file_name,
            "source": { "type": "text", "media_type": "text/plain", "data": String::from_utf8_lossy(bytes) }
        }),
    })
}

/// The Messages API request body for reading one statement.
// Spec: STM-1, STM-8
pub fn request_body(model: &str, file_name: &str, bytes: &[u8]) -> Result<Value, String> {
    Ok(json!({
        "model": model,
        "max_tokens": 16000,
        "fallbacks": "default",
        "system": reader::SYSTEM,
        "output_config": {
            "effort": "medium",
            "format": { "type": "json_schema", "schema": reader::schema() }
        },
        "messages": [{
            "role": "user",
            "content": [ file_block(file_name, bytes)?, { "type": "text", "text": reader::INSTRUCTION } ]
        }]
    }))
}

/// Parse a Messages API response. A refusal, a cut-off answer or one that doesn't
/// fit the schema is an error, never a partial reading.
// Spec: STM-8
pub fn parse_response(body: &str) -> Result<Reading, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("Unexpected answer from Anthropic: {e}"))?;
    match v["stop_reason"].as_str() {
        Some("refusal") => {
            let why = v["stop_details"]["explanation"].as_str().unwrap_or("no reason given");
            return Err(format!("The model declined to read this statement: {why}"));
        }
        Some("max_tokens") => return Err("The model's answer was cut off; the statement may be too long.".into()),
        _ => {}
    }
    let text: String = v["content"]
        .as_array()
        .map(|blocks| blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect())
        .unwrap_or_default();
    reader::parse_reading(&text)
}

/// Read a statement through Anthropic's API.
// Spec: STM-2, STM-3
pub async fn read_statement(api_key: &str, model: &str, file_name: &str, bytes: &[u8]) -> Result<Reading, String> {
    // Request-level options (fallbacks, effort) are Claude-specific; send them only to Claude models.
    let mut body = request_body(model, file_name, bytes)?;
    if !model.starts_with("claude-") {
        if let Some(o) = body.as_object_mut() {
            o.remove("fallbacks");
        }
    }
    let body = body.to_string();
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?;
    let mut last_err = String::new();
    for attempt in 0..3u64 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(4 * attempt)).await;
        }
        let resp = http
            .post(API_URL)
            .header("x-api-key", api_key)
            .header("anthropic-version", API_VERSION)
            .header("anthropic-beta", FALLBACK_BETA)
            .header("content-type", "application/json")
            .body(body.clone())
            .send()
            .await
            .map_err(|e| format!("Couldn't reach Anthropic's API: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        let message = || {
            serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from))
                .unwrap_or_else(|| format!("answered {status}"))
        };
        match status {
            200 => return parse_response(&text),
            401 | 403 => return Err("Anthropic rejected the API key. Check it under Statements.".into()),
            400 | 404 | 413 => return Err(format!("Anthropic couldn't read {file_name}: {}", message())),
            // Rate limits, overload and server errors are worth another try.
            429 | 500..=599 => last_err = format!("Anthropic: {}", message()),
            _ => return Err(format!("Anthropic: {}", message())),
        }
    }
    Err(format!("{last_err}; try again in a minute."))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: STM-8
    #[test]
    fn request_has_model_schema_and_document() {
        let b = request_body(DEFAULT_MODEL, "aarsopgoerelse-2022.pdf", b"%PDF-1.7 ...").unwrap();
        assert_eq!(b["model"], DEFAULT_MODEL);
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert_eq!(b["messages"][0]["content"][0]["type"], "document");
        assert_eq!(b["messages"][0]["content"][0]["source"]["media_type"], "application/pdf");
        let img = request_body(DEFAULT_MODEL, "depot.png", b"\x89PNG").unwrap();
        assert_eq!(img["messages"][0]["content"][0]["type"], "image");
        assert!(request_body(DEFAULT_MODEL, "x.docx", b"PK").is_err());
    }

    // Spec: STM-8
    #[test]
    fn parses_reading_and_rejects_refusals() {
        let reading = r#"{"as_of":"2022-12-31","document_kind":"Årsopgørelse 2022","account":"13486659","notes":"",
            "holdings":[{"name":"Amundi MSCI World V UCITS ETF Acc","isin":"LU1781541179","units":40,"price":null,
            "price_currency":null,"market_value":12345.6,"market_value_currency":"DKK"}]}"#;
        let body = json!({
            "stop_reason": "end_turn",
            "content": [{ "type": "thinking", "thinking": "" }, { "type": "text", "text": reading }]
        });
        let r = parse_response(&body.to_string()).unwrap();
        assert_eq!(r.as_of.as_deref(), Some("2022-12-31"));
        assert_eq!(r.holdings[0].market_value, Some(12345.6));

        let refused = json!({ "stop_reason": "refusal", "stop_details": { "explanation": "policy" }, "content": [] });
        assert!(parse_response(&refused.to_string()).unwrap_err().contains("declined"));
        let cut = json!({ "stop_reason": "max_tokens", "content": [{ "type": "text", "text": "{\"as_of\"" }] });
        assert!(parse_response(&cut.to_string()).unwrap_err().contains("cut off"));
    }
}
