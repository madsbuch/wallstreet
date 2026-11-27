//! Reading a statement through OpenRouter's chat completions API
//! (`POST https://openrouter.ai/api/v1/chat/completions`). A PDF goes in as a
//! `file` part with a base64 data URL (OpenRouter uses the model's native file
//! input where it has one), an image as an `image_url` part, and the answer is
//! constrained by `response_format: json_schema`, routed only to providers that
//! support it (`provider.require_parameters`).

use base64::Engine;
use serde_json::{json, Value};

use crate::reader::{self, FileKind, Reading};

const API_URL: &str = "https://openrouter.ai/api/v1/chat/completions";

/// The chat completions request body for reading one statement.
// Spec: STM-1, STM-8
pub fn request_body(model: &str, file_name: &str, bytes: &[u8]) -> Result<Value, String> {
    let b64 = || base64::engine::general_purpose::STANDARD.encode(bytes);
    let file_part = match reader::file_kind(file_name, bytes)? {
        FileKind::Pdf => json!({
            "type": "file",
            "file": { "filename": file_name, "file_data": format!("data:application/pdf;base64,{}", b64()) }
        }),
        FileKind::Image(media) => json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{media};base64,{}", b64()) }
        }),
        FileKind::Text => json!({
            "type": "text",
            "text": format!("The statement ({file_name}):\n\n{}", String::from_utf8_lossy(bytes))
        }),
    };
    Ok(json!({
        "model": model,
        "max_tokens": 16000,
        "messages": [
            { "role": "system", "content": reader::SYSTEM },
            { "role": "user", "content": [ file_part, { "type": "text", "text": reader::INSTRUCTION } ] }
        ],
        "response_format": {
            "type": "json_schema",
            "json_schema": { "name": "statement", "strict": true, "schema": reader::schema() }
        },
        "provider": { "require_parameters": true }
    }))
}

/// Parse a chat completions response. A filtered, cut-off or failed answer is an
/// error, never a partial reading.
// Spec: STM-8
pub fn parse_response(body: &str) -> Result<Reading, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("Unexpected answer from OpenRouter: {e}"))?;
    if let Some(msg) = v["error"]["message"].as_str() {
        return Err(format!("OpenRouter: {msg}"));
    }
    let choice = &v["choices"][0];
    match choice["finish_reason"].as_str() {
        Some("length") => return Err("The model's answer was cut off; the statement may be too long.".into()),
        Some("content_filter") => return Err("The model declined to read this statement.".into()),
        Some("error") => {
            let msg = choice["error"]["message"].as_str().unwrap_or("the provider returned an error");
            return Err(format!("OpenRouter: {msg}"));
        }
        _ => {}
    }
    let text = choice["message"]["content"].as_str().ok_or("The model returned no answer.")?;
    reader::parse_reading(text)
}

/// Read a statement through OpenRouter.
// Spec: STM-2, STM-3
pub async fn read_statement(api_key: &str, model: &str, file_name: &str, bytes: &[u8]) -> Result<Reading, String> {
    let body = request_body(model, file_name, bytes)?.to_string();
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
            .header("Authorization", format!("Bearer {api_key}"))
            .header("Content-Type", "application/json")
            .header("X-Title", "Wallstreet")
            .body(body.clone())
            .send()
            .await
            .map_err(|e| format!("Couldn't reach OpenRouter: {e}"))?;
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
            401 => return Err("OpenRouter rejected the API key. Check it under Statements.".into()),
            402 => return Err(format!("OpenRouter: not enough credits ({}).", message())),
            403 => return Err(format!("OpenRouter refused the request: {}", message())),
            400 | 404 | 413 => return Err(format!("OpenRouter couldn't read {file_name}: {}", message())),
            // Rate limits, provider errors and overload are worth another try.
            429 | 500..=599 => last_err = format!("OpenRouter: {}", message()),
            _ => return Err(format!("OpenRouter: {}", message())),
        }
    }
    Err(format!("{last_err}; try again in a minute."))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: STM-8
    #[test]
    fn request_sends_the_pdf_and_the_schema() {
        let b = request_body("anthropic/claude-opus-5.5", "aarsopgoerelse-2022.pdf", b"%PDF-1.7").unwrap();
        assert_eq!(b["model"], "anthropic/claude-opus-5.5");
        let part = &b["messages"][1]["content"][0];
        assert_eq!(part["type"], "file");
        assert!(part["file"]["file_data"].as_str().unwrap().starts_with("data:application/pdf;base64,"));
        assert_eq!(b["response_format"]["type"], "json_schema");
        assert_eq!(b["provider"]["require_parameters"], true);
        let img = request_body("m", "depot.jpg", b"\xff\xd8").unwrap();
        assert!(img["messages"][1]["content"][0]["image_url"]["url"].as_str().unwrap().starts_with("data:image/jpeg;base64,"));
    }

    // Spec: STM-8
    #[test]
    fn parses_answers_and_errors() {
        let reading = r#"{"as_of":"2022-12-31","document_kind":"Årsopgørelse","account":null,"notes":"","holdings":[]}"#;
        let ok = json!({ "choices": [{ "finish_reason": "stop", "message": { "role": "assistant", "content": reading } }] });
        assert_eq!(parse_response(&ok.to_string()).unwrap().as_of.as_deref(), Some("2022-12-31"));
        let cut = json!({ "choices": [{ "finish_reason": "length", "message": { "content": "{" } }] });
        assert!(parse_response(&cut.to_string()).unwrap_err().contains("cut off"));
        let err = json!({ "error": { "code": 402, "message": "Insufficient credits" } });
        assert!(parse_response(&err.to_string()).unwrap_err().contains("Insufficient credits"));
    }
}
