//! The ECB's euro foreign exchange reference rates, the official daily rates
//! Danish rates are derived from. Public data, no key: only currency codes and a
//! date range are sent.

use std::collections::BTreeMap;

use crate::fx::RATE_SCALE;

/// One observation: units of `currency` per euro on `date`.
#[derive(Debug, Clone, PartialEq)]
pub struct Obs {
    pub currency: String,
    pub date: String,
    pub per_eur: f64,
}

/// Parse the ECB data API's `csvdata` format, by header name.
pub fn parse_csv(text: &str) -> Result<Vec<Obs>, String> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().ok_or("The ECB returned nothing.")?.split(',').collect();
    let col = |name: &str| header.iter().position(|h| h.trim() == name);
    let (Some(cur), Some(date), Some(value)) = (col("CURRENCY"), col("TIME_PERIOD"), col("OBS_VALUE")) else {
        return Err("Unexpected response from the ECB.".into());
    };
    Ok(lines
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            let per_eur: f64 = f.get(value)?.trim().parse().ok()?;
            let obs = Obs { currency: f.get(cur)?.trim().to_string(), date: f.get(date)?.trim().to_string(), per_eur };
            (per_eur > 0.0).then_some(obs)
        })
        .collect())
}

/// DKK per unit of each currency, in micro-DKK, per day. A currency's rate is the
/// DKK rate divided by its own, both per euro; the euro's is the DKK rate.
// Spec: FX-7
pub fn dkk_rates(obs: &[Obs]) -> BTreeMap<String, BTreeMap<String, i64>> {
    let dkk: BTreeMap<&str, f64> =
        obs.iter().filter(|o| o.currency == "DKK").map(|o| (o.date.as_str(), o.per_eur)).collect();
    let mut out: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    let micro = |v: f64| (v * RATE_SCALE as f64).round() as i64;
    for (date, d) in &dkk {
        out.entry("EUR".into()).or_default().insert(date.to_string(), micro(*d));
    }
    for o in obs.iter().filter(|o| o.currency != "DKK") {
        if let Some(d) = dkk.get(o.date.as_str()) {
            out.entry(o.currency.clone()).or_default().insert(o.date.clone(), micro(d / o.per_eur));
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
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Client { http })
    }

    /// Daily reference rates for `currencies` (ISO codes; EUR needs only DKK)
    /// between two dates, `YYYY-MM-DD`.
    // Spec: FX-10
    pub async fn fetch(&self, currencies: &[String], from: &str, to: &str) -> Result<Vec<Obs>, String> {
        let mut codes: Vec<String> =
            currencies.iter().map(|c| c.to_uppercase()).filter(|c| c != "EUR" && c != "DKK").collect();
        codes.push("DKK".into());
        codes.sort();
        codes.dedup();
        let url = format!("https://data-api.ecb.europa.eu/service/data/EXR/D.{}.EUR.SP00.A", codes.join("+"));
        let resp = self
            .http
            .get(&url)
            .query(&[("startPeriod", from), ("endPeriod", to), ("format", "csvdata")])
            .send()
            .await
            .map_err(|e| format!("Couldn't reach the ECB: {e}"))?;
        let status = resp.status();
        let body = resp.text().await.map_err(|e| e.to_string())?;
        if status.as_u16() == 404 {
            // The ECB answers 404 when it has no rates in the period.
            return Ok(Vec::new());
        }
        if !status.is_success() {
            return Err(format!("The ECB answered {status}"));
        }
        parse_csv(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSV: &str = "KEY,FREQ,CURRENCY,CURRENCY_DENOM,EXR_TYPE,EXR_SUFFIX,TIME_PERIOD,OBS_VALUE,OBS_STATUS
EXR.D.DKK.EUR.SP00.A,D,DKK,EUR,SP00,A,2024-12-30,7.46,A
EXR.D.DKK.EUR.SP00.A,D,DKK,EUR,SP00,A,2024-12-31,7.4578,A
EXR.D.USD.EUR.SP00.A,D,USD,EUR,SP00,A,2024-12-30,1.0444,A
EXR.D.USD.EUR.SP00.A,D,USD,EUR,SP00,A,2024-12-31,1.0389,A
";

    #[test]
    fn parses_ecb_csv() {
        let obs = parse_csv(CSV).unwrap();
        assert_eq!(obs.len(), 4);
        assert_eq!(obs[1], Obs { currency: "DKK".into(), date: "2024-12-31".into(), per_eur: 7.4578 });
        assert!(parse_csv("nonsense\n1,2").is_err());
    }

    /// Live: `cargo test --lib ecb -- --ignored`. Not run in CI.
    #[test]
    #[ignore]
    fn live_year_end_rates() {
        let obs = tauri::async_runtime::block_on(Client::new().unwrap().fetch(
            &["EUR".to_string(), "USD".to_string()],
            "2024-12-27",
            "2024-12-31",
        ))
        .unwrap();
        let r = dkk_rates(&obs);
        println!("EUR {:?}\nUSD {:?}", r["EUR"], r["USD"]);
        assert_eq!(r["EUR"]["2024-12-31"], 7_457_800);
    }

    // Spec: FX-7
    #[test]
    fn cross_rates_through_the_euro() {
        let r = dkk_rates(&parse_csv(CSV).unwrap());
        assert_eq!(r["EUR"]["2024-12-31"], 7_457_800);
        // 7.4578 / 1.0389 = 7.178554…
        assert_eq!(r["USD"]["2024-12-31"], 7_178_554);
    }
}
