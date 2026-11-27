//! OpenFIGI (Bloomberg's open identifier mapping): ISIN → the tickers it trades
//! under, per exchange. Used when Yahoo's own ISIN search finds nothing. Public,
//! no key; only the ISIN is sent.

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub ticker: String,
    pub exch_code: String,
}

#[derive(Deserialize)]
struct Job {
    #[serde(default)]
    data: Vec<Listing>,
}

pub fn parse(json: &str) -> Result<Vec<Listing>, String> {
    let jobs: Vec<Job> = serde_json::from_str(json).map_err(|e| format!("Unexpected OpenFIGI response: {e}"))?;
    Ok(jobs.into_iter().flat_map(|j| j.data).collect())
}

/// The Yahoo symbol suffix for a Bloomberg exchange code, for the Yahoo exchange
/// codes `market::preferred_exchanges` ranks.
fn yahoo_exchange(exch_code: &str) -> Option<(&'static str, &'static str)> {
    // (Yahoo exchange code, symbol suffix)
    Some(match exch_code {
        "GY" | "GR" | "GF" | "GD" | "GM" | "GS" | "GH" | "GB" | "GI" => ("GER", ".DE"),
        "DC" => ("CPH", ".CO"),
        "US" | "UN" | "UW" | "UQ" | "UR" | "UA" | "UP" | "UF" | "UV" => ("NMS", ""),
        "LN" => ("LSE", ".L"),
        "NA" => ("AMS", ".AS"),
        "FP" => ("PAR", ".PA"),
        "IM" => ("MIL", ".MI"),
        "SW" | "SE" => ("EBS", ".SW"),
        "SS" => ("STO", ".ST"),
        "NO" => ("OSL", ".OL"),
        "FH" => ("HEL", ".HE"),
        _ => return None,
    })
}

/// A Bloomberg ticker as Yahoo writes it ("BRK/B" → "BRK-B").
fn yahoo_ticker(t: &str) -> Option<String> {
    let t = t.trim().replace('/', "-");
    (!t.is_empty() && t.len() <= 12 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')).then_some(t)
}

/// Yahoo symbols to try, best first: listings on the exchanges `preferred` ranks,
/// in that order; then, for an instrument only listed off-exchange, its tickers on
/// the first-choice exchange.
// Spec: PRC-13
pub fn candidates(listings: &[Listing], preferred: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for ex in preferred {
        for l in listings {
            if let (Some((code, suffix)), Some(t)) = (yahoo_exchange(&l.exch_code), yahoo_ticker(&l.ticker)) {
                // Yahoo's US exchanges share one suffix-less symbol.
                let matches = code == *ex || (code == "NMS" && ["NYQ", "NGM", "NCM", "ASE", "PCX", "BTS"].contains(ex));
                if matches {
                    push(format!("{t}{suffix}"));
                }
            }
        }
    }
    if let Some(first) = preferred.first() {
        let suffix = match *first {
            "GER" => ".DE",
            "CPH" => ".CO",
            "STO" => ".ST",
            "OSL" => ".OL",
            "HEL" => ".HE",
            "AMS" => ".AS",
            "PAR" => ".PA",
            _ => "",
        };
        for l in listings.iter().filter(|l| yahoo_exchange(&l.exch_code).is_none()) {
            if let Some(t) = yahoo_ticker(&l.ticker) {
                push(format!("{t}{suffix}"));
            }
        }
    }
    out
}

pub struct Client {
    http: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Client, String> {
        let http = reqwest::Client::builder()
            .user_agent("Wallstreet")
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Client { http })
    }

    /// Every listing OpenFIGI knows for an ISIN.
    // Spec: PRC-6
    pub async fn listings(&self, isin: &str) -> Result<Vec<Listing>, String> {
        let body = format!(r#"[{{"idType":"ID_ISIN","idValue":"{}"}}]"#, isin.replace('"', ""));
        let resp = self
            .http
            .post("https://api.openfigi.com/v3/mapping")
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Couldn't reach OpenFIGI: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("OpenFIGI answered {status}"));
        }
        parse(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(ticker: &str, exch: &str) -> Listing {
        Listing { ticker: ticker.into(), exch_code: exch.into() }
    }

    // Spec: PRC-13
    #[test]
    fn xetra_first_for_an_irish_etf() {
        // As OpenFIGI answered for IE00B53L3W79 (iShares Core EURO STOXX 50 Acc).
        let ls = vec![l("CSX5", "LN"), l("CSX5", "NA"), l("SXRT", "GF"), l("SXRT", "GR"), l("IVVPF", "US")];
        let c = candidates(&ls, crate::market::preferred_exchanges("IE00B53L3W79"));
        assert_eq!(c[0], "SXRT.DE");
        assert!(c.contains(&"CSX5.AS".to_string()));
    }

    // Spec: PRC-13
    #[test]
    fn us_share_and_off_exchange_fund() {
        let c = candidates(&[l("GOOGL", "US")], crate::market::preferred_exchanges("US02079K3059"));
        assert_eq!(c, vec!["GOOGL".to_string()]);
        // Only fund codes, as for LU1781541179: try the ticker on Xetra.
        let c = candidates(&[l("LCUW", "ER")], crate::market::preferred_exchanges("LU1781541179"));
        assert_eq!(c, vec!["LCUW.DE".to_string()]);
        let c = candidates(&[l("BRK/B", "UN")], crate::market::preferred_exchanges("US0846707026"));
        assert_eq!(c, vec!["BRK-B".to_string()]);
    }

    #[test]
    fn parses_mapping() {
        let json = r#"[{"data":[{"figi":"BBG000","ticker":"GOOGL","exchCode":"US","name":"ALPHABET INC-CL A","securityType2":"Common Stock"}]},{"warning":"No identifier found."}]"#;
        assert_eq!(parse(json).unwrap(), vec![l("GOOGL", "US")]);
    }
}
