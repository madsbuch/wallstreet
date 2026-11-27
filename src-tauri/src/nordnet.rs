//! Parser for Nordnet's "Transaktioner og notaer" CSV export.
//!
//! Nordnet exports are usually UTF-16LE with a BOM and tab-separated, with Danish
//! headers and decimal commas. Older exports are `;`-separated UTF-8. Columns are
//! matched by header name, not position, and several columns are named `Valuta`, so
//! the currency is taken from the `Valuta` column right after `Beløb`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TxKind {
    Buy,
    Sell,
    Dividend,
    Deposit,
    Withdrawal,
    Interest,
    Tax,
    /// Splits, mergers, securities moved in or out, and similar. These change
    /// holdings but are not modelled yet.
    CorporateAction,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    /// Stable dedupe key: `<depot>:<nordnet id>` (or a content hash if there is no id).
    pub key: String,
    pub nordnet_id: String,
    pub depot: String,
    /// ISO date `YYYY-MM-DD`.
    pub trade_date: String,
    pub booking_date: String,
    pub kind: TxKind,
    pub raw_type: String,
    pub name: String,
    pub isin: String,
    pub instrument_type: String,
    /// Absolute quantity in micro-units.
    pub qty: i64,
    /// Quantity in micro-units with the sign as in the file. For corporate actions
    /// the sign can carry the direction.
    #[serde(default)]
    pub qty_signed: i64,
    /// `Totalt antal`: the depot's holding of this ISIN after the transaction.
    #[serde(default)]
    pub total_qty: Option<i64>,
    /// `Indkøbsværdi` in øre: the acquisition value Nordnet holds for the row, e.g.
    /// for securities transferred in.
    #[serde(default)]
    pub purchase_value: Option<i64>,
    #[serde(default)]
    pub verification: String,
    /// Signed cash amount in øre, as in the file (negative for buys).
    pub amount: i64,
    pub currency: String,
    pub fees: i64,
    pub cancelled: bool,
    pub text: String,
}

impl Transaction {
    pub fn year(&self) -> Option<i32> {
        self.trade_date.get(0..4)?.parse().ok()
    }
}

#[derive(Debug, Default)]
pub struct ParseOutput {
    pub transactions: Vec<Transaction>,
    pub warnings: Vec<String>,
}

/// Decode file bytes, honouring UTF-16 and UTF-8 byte-order marks.
// Spec: NOR-1
pub fn decode_text(bytes: &[u8]) -> String {
    fn utf16(bytes: &[u8], le: bool) -> String {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    }
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        // UTF-16LE without BOM: ASCII header text has every second byte zero.
        [a, 0, b, 0, ..] if *a != 0 && *b != 0 => utf16(bytes, true),
        _ => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            // Fall back to Latin-1 / Windows-1252-ish decoding.
            Err(_) => bytes.iter().map(|&b| b as char).collect(),
        },
    }
}

/// Parse a decimal string into a fixed-point integer with `decimals` digits,
/// rounding half away from zero. `dec_sep` is the decimal separator; the other of
/// `,`/`.` and any whitespace are treated as thousands separators.
// Spec: NOR-4
pub fn parse_fixed(s: &str, decimals: u32, dec_sep: char) -> Option<i64> {
    let thousands = if dec_sep == ',' { '.' } else { ',' };
    let t: String = s
        .chars()
        .map(|c| if c == '\u{2212}' { '-' } else { c })
        .filter(|c| !c.is_whitespace() && *c != thousands)
        .collect();
    if t.is_empty() || t == "-" {
        return None;
    }
    let (neg, body) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, &t[..]),
    };
    let (int_part, frac_part) = match body.split_once(dec_sep) {
        Some((i, f)) => (i, f),
        None => (body, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.chars().all(|c| c.is_ascii_digit())
        || !frac_part.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let mut value: i64 = if int_part.is_empty() { 0 } else { int_part.parse().ok()? };
    let frac: Vec<u32> = frac_part.chars().map(|c| c.to_digit(10).unwrap()).collect();
    for i in 0..decimals as usize {
        value = value.checked_mul(10)?.checked_add(*frac.get(i).unwrap_or(&0) as i64)?;
    }
    if frac.get(decimals as usize).is_some_and(|d| *d >= 5) {
        value = value.checked_add(1)?;
    }
    Some(if neg { -value } else { value })
}

/// Normalise `YYYY-MM-DD`, `DD-MM-YYYY` or `DD.MM.YYYY` to `YYYY-MM-DD`.
pub fn normalise_date(s: &str) -> Option<String> {
    let s = s.trim();
    let parts: Vec<&str> = s.split(['-', '.', '/']).collect();
    if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let (y, m, d) = if parts[0].len() == 4 {
        (parts[0], parts[1], parts[2])
    } else if parts[2].len() == 4 {
        (parts[2], parts[1], parts[0])
    } else {
        return None;
    };
    Some(format!("{y}-{:0>2}-{:0>2}", m, d))
}

/// Map Nordnet's `Transaktionstype` to a kind. Labels seen in Nordnet's own
/// glossary include "Købt", "Solgt", "Udb.", "Udbytteskat", "Kupskat",
/// "Korr. af udb.", "Mak. udb", "Tild. Indlæg retter", "Emission indlæg VP",
/// "Rensning overf. VP", "Bytte indlæg VP" and "Split overf. VP". Order matters:
/// "UDBETALING" must not be read as a dividend ("UDB."), and "UDBYTTESKAT" is a tax.
// Spec: NOR-7, NOR-8, NOR-9
pub fn classify(raw_type: &str) -> TxKind {
    let t = raw_type.trim().to_uppercase();
    let has = |s: &str| t.contains(s);
    // Whole-word match, for words that also occur inside others ("UDBYTTE" ⊃ "BYTTE").
    let word = |w: &str| t.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
    if t.starts_with("KØB") || t == "BUY" || t.starts_with("KJØP") || t.starts_with("KÖP") {
        TxKind::Buy
    } else if t == "SOLGT" || t.starts_with("SALG") || t == "SELL" || t.starts_with("SÅLT") {
        TxKind::Sell
    } else if has("SPLIT")
        || has("EMISSION")
        || has("FUSION")
        || has("BYTNING")
        || word("BYTTE")
        || has("INDLÆG")
        || has("UDTAG")
        || has("TILDELING")
        || has("TILD.")
        || has("OMBYTNING")
        || has("UDTRÆKNING")
        || has("OVERF. VP")
        || has("RENSNING")
        || has("TILGANG")
        || has("AFGANG")
    {
        TxKind::CorporateAction
    } else if has("SKAT") || has("TAX") {
        TxKind::Tax
    } else if has("INDBETALING") || has("INDSKUD") || has("DEPOSIT") {
        TxKind::Deposit
    } else if has("HÆVNING") || has("UDBETALING") || has("WITHDRAWAL") {
        TxKind::Withdrawal
    } else if has("UDBYTTE") || has("UDB.") || t.ends_with("UDB") || has("DIVIDEND") {
        TxKind::Dividend
    } else if has("RENTE") || has("INTEREST") {
        TxKind::Interest
    } else {
        TxKind::Other
    }
}

/// Direction implied by a corporate-action label: `Some(-1)` out, `Some(1)` in.
pub fn direction_hint(raw_type: &str) -> Option<i64> {
    let t = raw_type.to_uppercase();
    let any = |ws: &[&str]| ws.iter().any(|w| t.contains(w));
    if any(&["UDTAG", "AFGANG", "UDGÅENDE", "UDTRÆK", "INDFRI"]) {
        Some(-1)
    } else if any(&["INDLÆG", "TILGANG", "INDGÅENDE", "TILD"]) {
        Some(1)
    } else {
        None
    }
}

/// Whether a row moves units of a security without being a trade (a split,
/// exchange, transfer, rights allotment, etc.).
// Spec: CA-1
pub fn is_holding_movement(t: &Transaction) -> bool {
    !t.isin.is_empty()
        && (t.qty != 0 || t.total_qty.is_some())
        && matches!(t.kind, TxKind::CorporateAction | TxKind::Other | TxKind::Deposit | TxKind::Withdrawal)
}

/// 64-bit FNV-1a. Stable across Rust versions, unlike `DefaultHasher`.
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

struct Columns {
    id: Option<usize>,
    booking: Option<usize>,
    trade: Option<usize>,
    depot: Option<usize>,
    kind: usize,
    name: Option<usize>,
    instrument_type: Option<usize>,
    isin: Option<usize>,
    qty: Option<usize>,
    fees: Option<usize>,
    amount: usize,
    currency: Option<usize>,
    text: Option<usize>,
    cancelled: Option<usize>,
    total_qty: Option<usize>,
    purchase_value: Option<usize>,
    verification: Option<usize>,
}

impl Columns {
    // Spec: NOR-2, NOR-3
    fn detect(header: &[String]) -> Result<Columns, String> {
        let norm: Vec<String> = header.iter().map(|h| h.trim().to_lowercase()).collect();
        let find = |names: &[&str]| names.iter().find_map(|n| norm.iter().position(|h| h == n));
        let amount = find(&["beløb", "amount"])
            .ok_or("No 'Beløb'/'Amount' column found. Is this a Nordnet transaction export?")?;
        let kind = find(&["transaktionstype", "transaction type", "transaktionstyp"])
            .ok_or("No 'Transaktionstype' column found. Is this a Nordnet transaction export?")?;
        let currency = norm
            .iter()
            .enumerate()
            .skip(amount + 1)
            .find(|(_, h)| *h == "valuta" || *h == "currency")
            .map(|(i, _)| i);
        let cols = Columns {
            id: find(&["id"]),
            booking: find(&["bogføringsdag", "bokføringsdag", "booking day", "bokföringsdag"]),
            trade: find(&["handelsdag", "trade day", "affärsdag"]),
            depot: find(&["depot", "portfolio", "konto"]),
            kind,
            name: find(&["værdipapirer", "værdipapir", "security", "värdepapper"]),
            instrument_type: find(&["instrumenttyp", "instrumenttype", "instrument type"]),
            isin: find(&["isin"]),
            qty: find(&["antal", "quantity", "antall"]),
            fees: find(&["samlede afgifter", "afgifter", "total fees", "kurtage"]),
            amount,
            currency,
            text: find(&["transaktionstekst", "transaction text"]),
            cancelled: find(&["makuleringsdato", "cancellation date"]),
            total_qty: find(&["totalt antal", "total quantity"]),
            purchase_value: find(&["indkøbsværdi", "purchase value"]),
            verification: find(&["verifikationsnummer", "verification number"]),
        };
        if cols.trade.is_none() && cols.booking.is_none() {
            return Err("No date column (Handelsdag/Bogføringsdag) found.".into());
        }
        Ok(cols)
    }
}

pub fn parse(bytes: &[u8]) -> Result<ParseOutput, String> {
    let text = decode_text(bytes);
    let first_line = text.lines().next().ok_or("The file is empty.")?;
    // Spec: NOR-1
    let delimiter = [b'\t', b';', b',']
        .into_iter()
        .max_by_key(|d| first_line.matches(*d as char).count())
        .unwrap();

    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut records = reader.records();
    let header: Vec<String> = records
        .next()
        .ok_or("The file is empty.")?
        .map_err(|e| e.to_string())?
        .iter()
        .map(|s| s.trim_start_matches('\u{feff}').to_string())
        .collect();
    let cols = Columns::detect(&header)?;
    let dec_sep = if header.iter().any(|h| h.trim().eq_ignore_ascii_case("beløb")) { ',' } else { '.' };

    let mut out = ParseOutput::default();
    for (line_no, rec) in records.enumerate() {
        let rec = match rec {
            Ok(r) => r,
            Err(e) => {
                out.warnings.push(format!("Line {}: {e}", line_no + 2));
                continue;
            }
        };
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let get = |c: Option<usize>| c.and_then(|i| rec.get(i)).map(str::trim).unwrap_or("").to_string();
        let raw_type = get(Some(cols.kind));
        let date_raw = {
            let t = get(cols.trade);
            if t.is_empty() { get(cols.booking) } else { t }
        };
        // Spec: NOR-6
        let Some(trade_date) = normalise_date(&date_raw) else {
            out.warnings.push(format!("Line {}: invalid date '{date_raw}', skipped", line_no + 2));
            continue;
        };
        let Some(amount) = parse_fixed(&get(Some(cols.amount)), 2, dec_sep).or_else(|| {
            // Rows without cash movement (e.g. some corporate actions) have an empty amount.
            get(Some(cols.amount)).is_empty().then_some(0)
        }) else {
            out.warnings.push(format!("Line {}: invalid amount, skipped", line_no + 2));
            continue;
        };
        let qty_signed = parse_fixed(&get(cols.qty), 6, dec_sep).unwrap_or(0);
        let depot = get(cols.depot);
        let nordnet_id = get(cols.id);
        // Spec: LED-2, LED-3
        let id_part = if nordnet_id.is_empty() {
            format!("h{:016x}", fnv1a(&rec.iter().collect::<Vec<_>>().join("\u{1f}")))
        } else {
            nordnet_id.clone()
        };
        out.transactions.push(Transaction {
            key: format!("{depot}:{id_part}"),
            nordnet_id,
            booking_date: normalise_date(&get(cols.booking)).unwrap_or_else(|| trade_date.clone()),
            trade_date,
            depot,
            kind: classify(&raw_type),
            raw_type,
            name: get(cols.name),
            isin: get(cols.isin).to_uppercase(),
            instrument_type: get(cols.instrument_type),
            qty: qty_signed.abs(),
            qty_signed,
            total_qty: parse_fixed(&get(cols.total_qty), 6, dec_sep),
            purchase_value: parse_fixed(&get(cols.purchase_value), 2, dec_sep),
            verification: get(cols.verification),
            amount,
            currency: get(cols.currency),
            fees: parse_fixed(&get(cols.fees), 2, dec_sep).unwrap_or(0),
            cancelled: !get(cols.cancelled).is_empty(),
            text: get(cols.text),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: NOR-4
    #[test]
    fn fixed_point() {
        assert_eq!(parse_fixed("1 234,56", 2, ','), Some(123456));
        assert_eq!(parse_fixed("-1.234,565", 2, ','), Some(-123457));
        assert_eq!(parse_fixed("1,234.5", 2, '.'), Some(123450));
        assert_eq!(parse_fixed("0,5", 6, ','), Some(500000));
        assert_eq!(parse_fixed("", 2, ','), None);
        assert_eq!(parse_fixed("abc", 2, ','), None);
    }

    #[test]
    fn dates() {
        assert_eq!(normalise_date("2024-03-05").as_deref(), Some("2024-03-05"));
        assert_eq!(normalise_date("5.3.2024").as_deref(), Some("2024-03-05"));
        assert_eq!(normalise_date("x"), None);
    }

    fn utf16le(s: &str) -> Vec<u8> {
        let mut v = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    // Spec: NOR-1, NOR-2, NOR-3
    #[test]
    fn parses_nordnet_export() {
        let csv = "Id\tBogføringsdag\tHandelsdag\tValørdag\tDepot\tTransaktionstype\tVærdipapirer\tISIN\tAntal\tKurs\tRente\tSamlede afgifter\tValuta\tBeløb\tValuta\tIndkøbsværdi\tValuta\tResultat\tValuta\tTotalt antal\tSaldo\tVekslingskurs\tTransaktionstekst\tMakuleringsdato\n\
            1001\t2024-01-10\t2024-01-08\t2024-01-10\t12345678\tKØBT\tiShares Core MSCI World\tIE00B4L5Y983\t10\t80,5\t\t29\tDKK\t-6 029,00\tDKK\t\t\t\t\t10\t0\t\t\t\n\
            1002\t2024-06-10\t2024-06-07\t2024-06-10\t12345678\tSOLGT\tNovo Nordisk B\tDK0062498333\t2\t900\t\t29\tDKK\t1 771,00\tDKK\t\t\t\t\t0\t0\t\t\t2024-06-11\n";
        let out = parse(&utf16le(csv)).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        assert_eq!(out.transactions.len(), 2);
        let t = &out.transactions[0];
        assert_eq!(t.key, "12345678:1001");
        assert_eq!(t.kind, TxKind::Buy);
        assert_eq!(t.isin, "IE00B4L5Y983");
        assert_eq!(t.qty, 10_000_000);
        assert_eq!(t.amount, -602_900);
        assert_eq!(t.currency, "DKK");
        assert_eq!(t.fees, 2_900);
        assert_eq!(t.trade_date, "2024-01-08");
        assert!(!t.cancelled);
        assert!(out.transactions[1].cancelled);
        assert_eq!(out.transactions[1].kind, TxKind::Sell);
    }

    // Spec: NOR-7, NOR-8, NOR-9
    #[test]
    fn classifies_types() {
        assert_eq!(classify("KØBT"), TxKind::Buy);
        assert_eq!(classify("SOLGT"), TxKind::Sell);
        assert_eq!(classify("UDBYTTE"), TxKind::Dividend);
        assert_eq!(classify("UDBYTTESKAT"), TxKind::Tax);
        assert_eq!(classify("AFGANG SPLIT"), TxKind::CorporateAction);
        assert_eq!(classify("INDBETALING"), TxKind::Deposit);
        assert_eq!(classify("UDBETALING"), TxKind::Withdrawal);
        assert_eq!(classify("Udb."), TxKind::Dividend);
        assert_eq!(classify("Korr. af udb."), TxKind::Dividend);
        assert_eq!(classify("Mak. udb"), TxKind::Dividend);
        assert_eq!(classify("Kupskat"), TxKind::Tax);
        assert_eq!(classify("Korr. af udbytteskat"), TxKind::Tax);
        assert_eq!(classify("Split overf. VP"), TxKind::CorporateAction);
        assert_eq!(classify("Bytte indlæg VP"), TxKind::CorporateAction);
        assert_eq!(classify("Tild. Indlæg retter"), TxKind::CorporateAction);
        assert_eq!(classify("Rensning overf. VP"), TxKind::CorporateAction);
        assert_eq!(direction_hint("BYTTE UDTAG VP"), Some(-1));
        assert_eq!(direction_hint("Bytte indlæg VP"), Some(1));
        assert_eq!(direction_hint("Split overf. VP"), None);
    }
}
