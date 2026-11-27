//! Nasdaq Nordic's public price data: official closes of instruments listed in
//! Copenhagen, Stockholm, Helsinki and Iceland, found by ISIN. Used where Yahoo's
//! history is missing, as it is for older prices of Danish investment funds. Only the
//! ISIN and the instrument's order book id are sent.
//!
//! Nasdaq's historical closes are adjusted for later splits (not for dividends), so
//! callers un-adjust them like Yahoo's.

use serde::Deserialize;

use crate::yahoo::Bar;

#[derive(Debug, Clone, PartialEq)]
pub struct Instrument {
    pub orderbook_id: String,
    pub symbol: String,
    pub asset_class: String,
    pub currency: String,
}

#[derive(Deserialize)]
struct SearchResp {
    data: Option<Vec<Group>>,
}
#[derive(Deserialize)]
struct Group {
    #[serde(default)]
    instruments: Vec<RawInstrument>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawInstrument {
    orderbook_id: String,
    #[serde(default)]
    isin: String,
    #[serde(default)]
    symbol: String,
    #[serde(default)]
    asset_class: String,
    #[serde(default)]
    currency: String,
}

/// The instrument with exactly this ISIN, if Nasdaq Nordic lists it.
pub fn parse_search(json: &str, isin: &str) -> Result<Option<Instrument>, String> {
    let r: SearchResp = serde_json::from_str(json).map_err(|e| format!("Unexpected Nasdaq response: {e}"))?;
    Ok(r.data.unwrap_or_default().into_iter().flat_map(|g| g.instruments).find(|i| i.isin == isin).map(|i| Instrument {
        orderbook_id: i.orderbook_id,
        symbol: i.symbol,
        asset_class: i.asset_class,
        currency: i.currency,
    }))
}

#[derive(Deserialize)]
struct ChartResp {
    data: Option<ChartData>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChartData {
    #[serde(rename = "CP", default)]
    cp: Vec<Point>,
}
#[derive(Deserialize)]
struct Point {
    z: PointZ,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PointZ {
    date_time: String,
    close: String,
}

/// Daily closes, oldest first. Numbers come as text, with thousands separators.
pub fn parse_chart(json: &str) -> Result<Vec<Bar>, String> {
    let r: ChartResp = serde_json::from_str(json).map_err(|e| format!("Unexpected Nasdaq response: {e}"))?;
    let mut bars: Vec<Bar> = r
        .data
        .map(|d| d.cp)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            let close: f64 = p.z.close.replace(',', "").trim().parse().ok()?;
            (close > 0.0 && p.z.date_time.len() >= 10).then(|| Bar { date: p.z.date_time[..10].to_string(), close })
        })
        .collect();
    bars.sort_by(|a, b| a.date.cmp(&b.date));
    Ok(bars)
}

pub struct Client {
    http: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Client, String> {
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Wallstreet)")
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Client { http })
    }

    async fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<String, String> {
        let resp = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .query(query)
            .send()
            .await
            .map_err(|e| format!("Couldn't reach Nasdaq: {e}"))?;
        let status = resp.status();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!("Nasdaq answered {status}"));
        }
        Ok(body)
    }

    // Spec: PRC-6
    pub async fn find(&self, isin: &str) -> Result<Option<Instrument>, String> {
        let body = self.get("https://api.nasdaq.com/api/nordic/search", &[("searchText", isin)]).await?;
        parse_search(&body, isin)
    }

    /// Daily closes between two dates, `YYYY-MM-DD`.
    // Spec: PRC-6
    pub async fn closes(&self, inst: &Instrument, from: &str, to: &str) -> Result<Vec<Bar>, String> {
        let url = format!("https://api.nasdaq.com/api/nordic/instruments/{}/chart", inst.orderbook_id);
        let body = self.get(&url, &[("assetClass", &inst.asset_class), ("fromDate", from), ("toDate", to)]).await?;
        parse_chart(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_and_chart() {
        let search = r#"{"data":[{"group":"Funds","instruments":[{"orderbookId":"TX212690","fullName":"Sparindex INDEX DJ Best-in-ClassWorld KL","isin":"DK0010297464","symbol":"SPIDJB","assetClass":"FUNDS","currency":"DKK"}]}],"messages":null}"#;
        let i = parse_search(search, "DK0010297464").unwrap().unwrap();
        assert_eq!((i.orderbook_id.as_str(), i.asset_class.as_str(), i.currency.as_str()), ("TX212690", "FUNDS", "DKK"));
        assert_eq!(parse_search(search, "DK0000000000").unwrap(), None);
        assert_eq!(parse_search(r#"{"data":null}"#, "X").unwrap(), None);

        let chart = r#"{"data":{"chartData":{},"CP":[{"z":{"dateTime":"2021-12-30","close":"1,234.50"},"x":1,"y":1},{"z":{"dateTime":"2021-12-29","close":"210.60"},"x":0,"y":0}]}}"#;
        assert_eq!(parse_chart(chart).unwrap(), vec![
            Bar { date: "2021-12-29".into(), close: 210.6 },
            Bar { date: "2021-12-30".into(), close: 1234.5 },
        ]);
    }
}
