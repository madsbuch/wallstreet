//! Reading a financial statement with a language model: what both services share
//! (the instructions, the output schema, the reading) and the choice between them.
//! The service, key and model are settings (`settings::Settings`); nothing here
//! writes to the ledger.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::settings::{Provider, Settings};
use crate::{claude, openrouter};

/// Requests to either service are capped around 32 MB; base64 adds a third.
pub const MAX_FILE_BYTES: usize = 22 * 1024 * 1024;

// Spec: keel.JSN-3
// A sloppy answer degrades instead of failing: a missing field takes its default
// and a number written as text is read (an unreadable one is simply absent).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct ReadHolding {
    pub name: String,
    pub isin: Option<String>,
    #[serde(deserialize_with = "lenient_number")]
    pub units: Option<f64>,
    #[serde(deserialize_with = "lenient_number")]
    pub price: Option<f64>,
    pub price_currency: Option<String>,
    #[serde(deserialize_with = "lenient_number")]
    pub market_value: Option<f64>,
    pub market_value_currency: Option<String>,
}

/// What the model read from one statement.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Reading {
    /// The date the holdings are valued at, `YYYY-MM-DD`.
    pub as_of: Option<String>,
    pub document_kind: String,
    pub account: Option<String>,
    pub holdings: Vec<ReadHolding>,
    pub notes: String,
}

/// A number, a number written as text (`"1.234,50"`, `"1 234.5"`, `"12%"` is not one),
/// or nothing. Text that isn't a number becomes `None` rather than an error.
fn lenient_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_f64(),
        Value::String(t) => number_from_text(&t),
        _ => None,
    })
}

fn number_from_text(text: &str) -> Option<f64> {
    let t: String = text.chars().filter(|c| !c.is_whitespace() && *c != '\'').collect();
    // With both separators the last one is the decimal point; a lone comma is one too.
    let t = match (t.rfind('.'), t.rfind(',')) {
        (Some(dot), Some(comma)) if comma > dot => t.replace('.', "").replace(',', "."),
        (Some(_), Some(_)) => t.replace(',', ""),
        (None, Some(_)) if t.matches(',').count() == 1 => t.replace(',', "."),
        (None, Some(_)) => t.replace(',', ""),
        _ => t,
    };
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

pub const SYSTEM: &str = "You read financial statements from a Danish investor's broker (usually Nordnet): annual statements \
(årsopgørelse), depot or portfolio statements and similar. Report what the statement says, exactly as stated, and \
nothing else.\n\
- as_of: the date the holdings are valued at (for an annual statement for 2022, the year-end valuation date, \
usually 2022-12-31), as YYYY-MM-DD. Null if the statement shows no holdings valuation date.\n\
- holdings: one entry per security held at that date, with its name as printed, its ISIN if printed, the number \
of units, the price per unit and the market value (kursværdi) with their currencies as printed. Danish number \
formats use a decimal comma and dot thousands separators: 1.234,56 is 1234.56. Use null for anything not printed; \
never compute or guess a value.\n\
- Leave out cash, totals, and securities bought or sold that are not held at the valuation date.\n\
- account: the depot or account number if printed.\n\
- document_kind: a few words on what the document is.\n\
- notes: anything that makes the values uncertain (unreadable figures, several valuation dates, partial pages), \
or an empty string.";

pub const INSTRUCTION: &str = "Read the holdings and their values from this statement.";

pub fn schema() -> Value {
    let nullable = |t: &str| json!({ "anyOf": [{ "type": t }, { "type": "null" }] });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["as_of", "document_kind", "account", "holdings", "notes"],
        "properties": {
            "as_of": nullable("string"),
            "document_kind": { "type": "string" },
            "account": nullable("string"),
            "notes": { "type": "string" },
            "holdings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "isin", "units", "price", "price_currency", "market_value", "market_value_currency"],
                    "properties": {
                        "name": { "type": "string" },
                        "isin": nullable("string"),
                        "units": nullable("number"),
                        "price": nullable("number"),
                        "price_currency": nullable("string"),
                        "market_value": nullable("number"),
                        "market_value_currency": nullable("string"),
                    }
                }
            }
        }
    })
}

/// What kind of file this is, by name and first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Pdf,
    Image(&'static str),
    Text,
}

pub fn file_kind(file_name: &str, bytes: &[u8]) -> Result<FileKind, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{file_name} is too large to send ({} MB; the limit is 22 MB).", bytes.len() / 1_048_576));
    }
    let lower = file_name.to_lowercase();
    Ok(if lower.ends_with(".pdf") || bytes.starts_with(b"%PDF") {
        FileKind::Pdf
    } else if lower.ends_with(".png") {
        FileKind::Image("image/png")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        FileKind::Image("image/jpeg")
    } else if lower.ends_with(".webp") {
        FileKind::Image("image/webp")
    } else if lower.ends_with(".txt") || lower.ends_with(".csv") || lower.ends_with(".md") {
        FileKind::Text
    } else {
        return Err(format!("{file_name}: only PDF, PNG, JPEG, WebP and text files can be read."));
    })
}

/// Parse the model's JSON answer. Some providers wrap it in a code fence.
pub fn parse_reading(text: &str) -> Result<Reading, String> {
    let t = text.trim();
    let t = t.strip_prefix("```json").or_else(|| t.strip_prefix("```")).unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t).trim();
    serde_json::from_str(t).map_err(|e| format!("The model's answer didn't fit the expected form: {e}"))
}

/// Read a statement with the service, key and model chosen in settings.
// Spec: STM-2, STM-8, STM-9
pub async fn read(settings: &Settings, file_name: &str, bytes: &[u8]) -> Result<Reading, String> {
    let provider = settings.provider;
    let key = settings
        .api_key(provider)
        .ok_or_else(|| format!("Add an API key for {} under Statements first.", provider.label()))?;
    let model = settings.model();
    match provider {
        Provider::OpenRouter => openrouter::read_statement(&key, &model, file_name, bytes).await,
        Provider::Anthropic => claude::read_statement(&key, &model, file_name, bytes).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_in_a_code_fence_still_parse() {
        let r = parse_reading("```json\n{\"as_of\":null,\"document_kind\":\"x\",\"account\":null,\"holdings\":[],\"notes\":\"\"}\n```").unwrap();
        assert_eq!(r.document_kind, "x");
        assert!(parse_reading("not json").is_err());
    }

    // Spec: keel.JSN-3
    #[test]
    fn sloppy_answers_degrade_instead_of_failing() {
        let r = parse_reading(r#"{"holdings":[{"name":"A","units":"1.234,5","price":"12.5"},{"units":"n/a","market_value":null}]}"#)
            .unwrap();
        assert_eq!(r.document_kind, "");
        assert_eq!(r.as_of, None);
        assert_eq!(r.holdings[0].units, Some(1234.5));
        assert_eq!(r.holdings[0].price, Some(12.5));
        assert_eq!(r.holdings[1].name, "");
        assert_eq!(r.holdings[1].units, None);
        assert_eq!(number_from_text("1 234,56"), Some(1234.56));
        assert_eq!(number_from_text("1,234.56"), Some(1234.56));
        assert_eq!(number_from_text("12%"), None);
    }

    #[test]
    fn file_kinds() {
        assert_eq!(file_kind("a.PDF", b"x").unwrap(), FileKind::Pdf);
        assert_eq!(file_kind("scan", b"%PDF-1.4").unwrap(), FileKind::Pdf);
        assert_eq!(file_kind("a.png", b"").unwrap(), FileKind::Image("image/png"));
        assert!(file_kind("a.docx", b"PK").is_err());
    }
}
