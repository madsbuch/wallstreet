//! Pairing codes: what a device shows (as a QR code, or text to paste) so another
//! can join, or be joined.

use base64::Engine;
use serde::{Deserialize, Serialize};

use super::session::CodeRole;
use super::wire;

/// How long a pairing code works (spec value `tandem.pairing-lifetime`, 10 min).
// Spec: tandem.SYN-9
pub const LIFETIME_SECS: i64 = 10 * 60;

const PREFIX: &str = "wallstreet-pair:";

/// What a pairing code holds. The token is secret to the two devices; the rest
/// says where the showing device is and which key it will prove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    /// Format version.
    pub v: u32,
    /// The build's flavour: development and release builds never pair.
    pub f: String,
    pub r: CodeRole,
    pub t: String,
    /// The showing device's public key.
    pub k: String,
    /// Its addresses, "ip:port".
    pub a: Vec<String>,
    /// Its name.
    pub n: String,
    /// When the code stops working, in Unix seconds.
    pub e: i64,
}

pub fn new_token() -> String {
    let bytes: [u8; 16] = rand::random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn encode(code: &Code) -> String {
    let json = serde_json::to_vec(code).unwrap_or_default();
    format!("{PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json))
}

/// Read a code that was scanned or pasted.
// Spec: tandem.SYN-19, tandem.SYN-21
pub fn decode(text: &str, now: i64) -> Result<Code, String> {
    let body = text.trim().strip_prefix(PREFIX).ok_or("This isn't a Wallstreet pairing code.")?;
    let json = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(body.trim())
        .map_err(|_| "The pairing code is damaged; scan or copy it again.".to_string())?;
    let code: Code = serde_json::from_slice(&json).map_err(|_| "The pairing code is damaged; scan or copy it again.".to_string())?;
    if code.v != 1 {
        return Err("The pairing code comes from another version of Wallstreet; update both.".into());
    }
    if code.f != wire::flavour() {
        return Err("The pairing code comes from a development build, and this is the released app, or the other way round; they never sync.".into());
    }
    if code.e <= now {
        return Err("The pairing code has expired; show a new one.".into());
    }
    Ok(code)
}

/// The tag a device showing a code announces beside itself: derived from the
/// code's token, never the token.
// Spec: tandem.SYN-25
pub fn tag(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("wallstreet-pair/{token}").as_bytes());
    wire::hex(&h[..8])
}

/// The code as a QR code, in SVG.
pub fn qr_svg(text: &str) -> Result<String, String> {
    let qr = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::L).map_err(|e| e.to_string())?;
    Ok(qr.render::<qrcode::render::svg::Color<'_>>().min_dimensions(240, 240).quiet_zone(true).build())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(e: i64) -> Code {
        Code { v: 1, f: wire::flavour().into(), r: CodeRole::Invite, t: new_token(), k: "ab".into(), a: vec!["192.168.1.5:47391".into()], n: "Mac".into(), e }
    }

    // Spec: tandem.SYN-9, tandem.SYN-21
    #[test]
    fn a_code_reads_back_until_it_expires() {
        let c = sample(1_000 + LIFETIME_SECS);
        let text = encode(&c);
        assert_eq!(decode(&format!("  {text}\n"), 1_000).unwrap(), c, "pasted with whitespace");
        assert!(decode(&text, 1_000 + LIFETIME_SECS).unwrap_err().contains("expired"));
        assert!(decode("hello", 0).is_err());
        assert!(qr_svg(&text).unwrap().starts_with("<?xml"));
    }

    // Spec: tandem.SYN-19
    #[test]
    fn a_code_from_the_other_flavour_is_refused() {
        let mut c = sample(i64::MAX);
        c.f = if wire::flavour() == "dev" { "release".into() } else { "dev".into() };
        assert!(decode(&encode(&c), 0).unwrap_err().contains("development build"));
    }

    // Spec: tandem.SYN-6, tandem.SYN-25
    #[test]
    fn tags_never_give_away_what_they_derive_from() {
        let token = new_token();
        assert!(!tag(&token).contains(&token));
        assert_eq!(tag(&token), tag(&token));
        assert_ne!(tag(&token), tag(&new_token()));
        let collection = crate::db::new_id();
        let t = super::super::session::collection_tag(&collection);
        assert!(!collection.contains(&t) && !t.contains(&collection));
        assert_eq!(t.len(), 16);
    }
}
