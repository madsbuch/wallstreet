//! Reader for SKAT's positive list of share-based investment companies
//! ("ABIS-listen", aktiebaserede investeringsselskaber).
//!
//! Instruments on the list are taxed under lagerbeskatning as **aktieindkomst**
//! (ABL § 19 B). The layout of the spreadsheet changes from year to year, so the
//! reader looks for an `ISIN` header and a name column (`navn`/`name`), and falls back
//! to scanning every cell for valid ISINs.

use std::collections::BTreeMap;
use std::io::Cursor;

use calamine::{open_workbook_auto_from_rs, Data, Reader};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PositivEntry {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Positivliste {
    pub source_file: String,
    pub imported_at_unix: u64,
    pub entries: BTreeMap<String, PositivEntry>,
}

/// Structural ISIN check: 2 letters, 9 alphanumerics, 1 check digit, and a valid
/// Luhn checksum over the expanded digits.
// Spec: POS-2
pub fn is_isin(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 12
        || !b[..2].iter().all(u8::is_ascii_uppercase)
        || !b[2..11].iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        || !b[11].is_ascii_digit()
    {
        return false;
    }
    let digits: Vec<u32> = b
        .iter()
        .flat_map(|&c| {
            let v = if c.is_ascii_digit() { (c - b'0') as u32 } else { (c - b'A') as u32 + 10 };
            if v >= 10 { vec![v / 10, v % 10] } else { vec![v] }
        })
        .collect();
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| if i % 2 == 1 { let x = d * 2; x / 10 + x % 10 } else { d })
        .sum();
    sum % 10 == 0
}

fn cell_text(c: &Data) -> String {
    match c {
        Data::Empty => String::new(),
        other => other.to_string().trim().to_string(),
    }
}

// Spec: POS-1, POS-4
pub fn parse(bytes: Vec<u8>) -> Result<BTreeMap<String, PositivEntry>, String> {
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| format!("Could not read the spreadsheet: {e}"))?;
    let mut entries = BTreeMap::new();
    for sheet in wb.sheet_names().to_owned() {
        let Ok(range) = wb.worksheet_range(&sheet) else { continue };
        let rows: Vec<Vec<String>> = range.rows().map(|r| r.iter().map(cell_text).collect()).collect();

        // Find a header row with an ISIN column within the first 50 rows.
        let header = rows.iter().take(50).enumerate().find_map(|(ri, r)| {
            let isin_col = r.iter().position(|c| c.to_lowercase().contains("isin"))?;
            let name_col = r.iter().position(|c| {
                let l = c.to_lowercase();
                l.contains("navn") || l.contains("name")
            });
            Some((ri, isin_col, name_col))
        });

        match header {
            Some((hr, isin_col, name_col)) => {
                for r in &rows[hr + 1..] {
                    let isin = r.get(isin_col).map(|s| s.to_uppercase()).unwrap_or_default();
                    if is_isin(&isin) {
                        let name = name_col.and_then(|c| r.get(c)).cloned().unwrap_or_default();
                        entries.insert(isin, PositivEntry { name });
                    }
                }
            }
            None => {
                for r in &rows {
                    for c in r {
                        let up = c.to_uppercase();
                        if is_isin(&up) {
                            entries.entry(up).or_insert(PositivEntry { name: String::new() });
                        }
                    }
                }
            }
        }
    }
    if entries.is_empty() {
        return Err("No valid ISINs found in the spreadsheet. Is this SKAT's positivliste?".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: POS-2
    #[test]
    fn isin_checksum() {
        assert!(is_isin("IE00B4L5Y983"));
        assert!(is_isin("DK0062498333"));
        assert!(is_isin("US0378331005"));
        assert!(!is_isin("IE00B4L5Y984"));
        assert!(!is_isin("ISIN"));
    }
}
