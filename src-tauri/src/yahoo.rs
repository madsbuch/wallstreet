//! Minimal Yahoo Finance client: ISIN search and daily chart history.
//!
//! Only public identifiers (ISINs and ticker symbols) are sent. No quantities,
//! amounts or account data leave the device. Parsing is separate from HTTP so it can
//! be unit-tested on fixture JSON.

use std::collections::BTreeMap;

use serde::Deserialize;

/// Retries of a request Yahoo answers with 429 (spec value `prices.retries`).
pub const RETRIES: u64 = 2;
/// How much each pause before a retry grows, in ms (spec value `prices.retry-pause`).
pub const RETRY_PAUSE_MS: u64 = 1500;

const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub symbol: String,
    /// Yahoo exchange code, e.g. `GER` (Xetra), `CPH`, `NMS`.
    #[serde(default)]
    pub exchange: String,
    #[serde(default)]
    pub exch_disp: String,
    #[serde(default)]
    pub quote_type: String,
    #[serde(default)]
    pub longname: Option<String>,
    #[serde(default)]
    pub shortname: Option<String>,
    #[serde(default)]
    pub is_yahoo_finance: Option<bool>,
}

impl Quote {
    pub fn name(&self) -> String {
        self.longname.clone().or_else(|| self.shortname.clone()).unwrap_or_default()
    }
}

/// A trading day's close. `close` is split-adjusted, as Yahoo reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// Local trading date, `YYYY-MM-DD`.
    pub date: String,
    pub close: f64,
}

/// A split taking effect on `date`: each old unit became `ratio` new units.
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub date: String,
    pub ratio: f64,
}

#[derive(Debug, Clone)]
pub struct Chart {
    pub symbol: String,
    pub currency: String,
    pub exchange: String,
    pub bars: Vec<Bar>,
    pub splits: Vec<Split>,
    pub last_price: Option<f64>,
    pub last_date: Option<String>,
}

/// `YYYY-MM-DD` for a Unix time shifted by `offset` seconds.
pub fn civil_date(unix: i64, offset: i64) -> String {
    let days = (unix + offset).div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

#[derive(Deserialize)]
struct SearchResp {
    #[serde(default)]
    quotes: Vec<Quote>,
}

pub fn parse_search(json: &str) -> Result<Vec<Quote>, String> {
    let r: SearchResp = serde_json::from_str(json).map_err(|e| format!("Unexpected search response: {e}"))?;
    Ok(r.quotes.into_iter().filter(|q| q.is_yahoo_finance != Some(false) && !q.symbol.is_empty()).collect())
}

#[derive(Deserialize)]
struct ChartResp {
    chart: ChartInner,
}
#[derive(Deserialize)]
struct ChartInner {
    result: Option<Vec<ChartResult>>,
    error: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct ChartResult {
    meta: Meta,
    #[serde(default)]
    timestamp: Vec<i64>,
    #[serde(default)]
    events: Option<Events>,
    indicators: Indicators,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    currency: Option<String>,
    symbol: String,
    #[serde(default)]
    exchange_name: String,
    regular_market_price: Option<f64>,
    regular_market_time: Option<i64>,
    #[serde(default)]
    gmtoffset: i64,
}
#[derive(Deserialize)]
struct Events {
    #[serde(default)]
    splits: BTreeMap<String, RawSplit>,
}
#[derive(Deserialize)]
struct RawSplit {
    date: i64,
    numerator: f64,
    denominator: f64,
}
#[derive(Deserialize)]
struct Indicators {
    #[serde(default)]
    quote: Vec<QuoteInd>,
}
#[derive(Deserialize)]
struct QuoteInd {
    #[serde(default)]
    close: Vec<Option<f64>>,
}

pub fn parse_chart(json: &str) -> Result<Chart, String> {
    let r: ChartResp = serde_json::from_str(json).map_err(|e| format!("Unexpected chart response: {e}"))?;
    if let Some(e) = r.chart.error.filter(|e| !e.is_null()) {
        return Err(format!("Yahoo error: {e}"));
    }
    let res = r.chart.result.and_then(|mut v| v.pop()).ok_or("Yahoo returned no data")?;
    let off = res.meta.gmtoffset;
    let closes = res.indicators.quote.into_iter().next().map(|q| q.close).unwrap_or_default();
    let bars = res
        .timestamp
        .iter()
        .zip(closes)
        .filter_map(|(t, c)| c.filter(|c| c.is_finite() && *c > 0.0).map(|close| Bar { date: civil_date(*t, off), close }))
        .collect();
    let mut splits: Vec<Split> = res
        .events
        .map(|e| e.splits.into_values().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.numerator > 0.0 && s.denominator > 0.0)
        .map(|s| Split { date: civil_date(s.date, off), ratio: s.numerator / s.denominator })
        .collect();
    splits.sort_by(|a, b| a.date.cmp(&b.date));
    Ok(Chart {
        symbol: res.meta.symbol,
        currency: res.meta.currency.unwrap_or_default(),
        exchange: res.meta.exchange_name,
        bars,
        splits,
        last_price: res.meta.regular_market_price,
        last_date: res.meta.regular_market_time.map(|t| civil_date(t, off)),
    })
}

pub struct Client {
    http: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Client, String> {
        let http = reqwest::Client::builder()
            .user_agent(UA)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Client { http })
    }

    async fn get(&self, url: &str, query: &[(&str, String)]) -> Result<String, String> {
        // Spec: PRC-12
        for attempt in 0..=RETRIES {
            let resp = self.http.get(url).query(query).send().await.map_err(|e| format!("Network error: {e}"))?;
            let status = resp.status();
            if status.as_u16() == 429 && attempt < RETRIES {
                tokio::time::sleep(std::time::Duration::from_millis(RETRY_PAUSE_MS * (attempt + 1))).await;
                continue;
            }
            let body = resp.text().await.map_err(|e| e.to_string())?;
            if status.is_success() || status.as_u16() == 404 {
                return Ok(body);
            }
            return Err(format!("Yahoo answered {status}"));
        }
        Err("Yahoo is rate-limiting requests. Try again in a few minutes.".into())
    }

    // Spec: PRC-6
    pub async fn search(&self, query: &str) -> Result<Vec<Quote>, String> {
        let body = self
            .get(
                "https://query2.finance.yahoo.com/v1/finance/search",
                &[("q", query.to_string()), ("quotesCount", "10".into()), ("newsCount", "0".into())],
            )
            .await?;
        parse_search(&body)
    }

    /// Daily history between two Unix times, including split events.
    // Spec: PRC-6
    pub async fn chart(&self, symbol: &str, from: i64, to: i64) -> Result<Chart, String> {
        let url = format!("https://query1.finance.yahoo.com/v8/finance/chart/{}", urlencode(symbol));
        let body = self
            .get(
                &url,
                &[
                    ("period1", from.to_string()),
                    ("period2", to.to_string()),
                    ("interval", "1d".into()),
                    ("events", "split".into()),
                    ("includeAdjustedClose", "false".into()),
                ],
            )
            .await?;
        parse_chart(&body)
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'^' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(civil_date(0, 0), "1970-01-01");
        // 2023-12-29 08:00 Berlin = 07:00 UTC.
        assert_eq!(civil_date(1_703_833_200, 3600), "2023-12-29");
    }

    // Spec: PRC-5
    #[test]
    fn parses_chart_with_split() {
        let json = r#"{"chart":{"result":[{"meta":{"currency":"DKK","symbol":"NOVO-B.CO","exchangeName":"CPH",
            "regularMarketPrice":277.6,"regularMarketTime":1795640402,"gmtoffset":3600},
            "timestamp":[1695798000,1695884400,1695970800],
            "events":{"splits":{"1695884400":{"date":1695884400,"numerator":2,"denominator":1,"splitRatio":"2:1"}}},
            "indicators":{"quote":[{"close":[620.5,null,628.0]}]}}],"error":null}}"#;
        let c = parse_chart(json).unwrap();
        assert_eq!(c.currency, "DKK");
        assert_eq!(c.bars.len(), 2);
        assert_eq!(c.splits, vec![Split { date: "2023-09-28".into(), ratio: 2.0 }]);
        assert_eq!(c.last_price, Some(277.6));
    }

    #[test]
    fn parses_search() {
        let json = r#"{"quotes":[
            {"exchange":"GER","shortname":"ISHSIII-CORE MSCI WORLD U.ETF","quoteType":"ETF","symbol":"EUNL.DE","longname":"iShares Core MSCI World UCITS ETF USD (Acc)","exchDisp":"XETRA","isYahooFinance":true},
            {"exchange":"LSE","quoteType":"ETF","symbol":"SWDA.L","exchDisp":"London","isYahooFinance":true}]}"#;
        let q = parse_search(json).unwrap();
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].exchange, "GER");
        assert_eq!(q[0].name(), "iShares Core MSCI World UCITS ETF USD (Acc)");
    }

    #[test]
    fn chart_error_is_reported() {
        let json = r#"{"chart":{"result":null,"error":{"code":"Not Found","description":"No data found, symbol may be delisted"}}}"#;
        assert!(parse_chart(json).unwrap_err().contains("delisted"));
    }
}
