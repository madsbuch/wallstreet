//! The channel between two devices: the Noise protocol (XX, with each device's
//! static key) over a TCP stream, carrying JSON messages.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::store::Change;

/// The Noise pattern and primitives.
const PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
/// A Noise message is at most this long; a JSON message is split across several.
const NOISE_MAX: usize = 65_535;
const CHUNK: usize = NOISE_MAX - 16 - 1;
/// No message is longer than this, whole.
const MESSAGE_MAX: usize = 64 * 1024 * 1024;

/// What a build is: development and release builds never talk to each other.
// Spec: tandem.SYN-19, DEV-1
pub fn flavour() -> &'static str {
    if cfg!(debug_assertions) { "dev" } else { "release" }
}

/// Bound into the handshake, so a device of another flavour or protocol can't
/// complete it.
fn prologue(flavour: &str) -> Vec<u8> {
    format!("wallstreet-sync/1/{flavour}").into_bytes()
}

fn params() -> snow::params::NoiseParams {
    // The pattern is a constant that parses.
    PATTERN.parse().unwrap_or_else(|_| unreachable!("{PATTERN} is a valid Noise pattern"))
}

/// A new static key pair, hex-encoded: (secret, public).
pub fn generate_keys() -> (String, String) {
    let kp = snow::Builder::new(params()).generate_keypair().unwrap_or_else(|e| unreachable!("key generation: {e}"));
    (hex(&kp.private), hex(&kp.public))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 2 != 0 {
        return Err("odd-length key".into());
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| e.to_string())).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Intent {
    /// Sync two devices of a collection, named by its tag.
    Sync { collection: String },
    /// Join by a pairing code: proves the code was seen.
    Pair { token: String },
    /// Only see whether the other answers and lets this device in.
    Check,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub proto: u32,
    /// The newest migration this device has run.
    pub schema: String,
    /// The sender's device id.
    pub device: String,
    pub name: String,
    pub intent: Intent,
    /// How far the sender has pulled the receiver's changes, and under which id.
    pub pulled_you: Option<(String, i64)>,
}

/// Why a device turned the other away.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// Its key isn't one of the collection's devices.
    NotMember,
    /// The two run different versions of the app's data.
    Schema,
    /// The pairing code is unknown, used or expired.
    BadCode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "t", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Msg {
    Hello(Hello),
    Refused { reason: Refusal },
    /// Pairing: the device of the collection lets the other in.
    Welcome { collection: String },
    Pull { since: i64 },
    Changes { changes: Vec<Change>, upto: i64, more: bool },
    Bye,
}

/// An open, encrypted channel, and the static key the other proved.
pub struct Channel<S> {
    stream: S,
    noise: snow::TransportState,
    pub remote_key: String,
}

async fn send_frame<S: AsyncWrite + Unpin>(s: &mut S, frame: &[u8]) -> Result<(), String> {
    let len = u16::try_from(frame.len()).map_err(|_| "frame too long".to_string())?;
    s.write_all(&len.to_be_bytes()).await.map_err(|e| e.to_string())?;
    s.write_all(frame).await.map_err(|e| e.to_string())?;
    s.flush().await.map_err(|e| e.to_string())
}

async fn recv_frame<S: AsyncRead + Unpin>(s: &mut S) -> Result<Vec<u8>, String> {
    let mut len = [0u8; 2];
    s.read_exact(&mut len).await.map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; u16::from_be_bytes(len) as usize];
    s.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
    Ok(buf)
}

fn builder<'a>(secret: &'a [u8], prologue: &'a [u8]) -> Result<snow::Builder<'a>, String> {
    snow::Builder::new(params())
        .local_private_key(secret)
        .and_then(|b| b.prologue(prologue))
        .map_err(|e| e.to_string())
}

/// Open the channel as the device that connected.
// Spec: tandem.SYN-7
pub async fn initiate<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S, secret_hex: &str, flavour: &str) -> Result<Channel<S>, String> {
    let secret = unhex(secret_hex)?;
    let prologue = prologue(flavour);
    let mut hs = builder(&secret, &prologue)?.build_initiator().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; NOISE_MAX];
    let n = hs.write_message(&[], &mut buf).map_err(|e| e.to_string())?;
    send_frame(&mut stream, &buf[..n]).await?;
    let msg = recv_frame(&mut stream).await?;
    hs.read_message(&msg, &mut buf).map_err(|e| format!("handshake: {e}"))?;
    let n = hs.write_message(&[], &mut buf).map_err(|e| e.to_string())?;
    send_frame(&mut stream, &buf[..n]).await?;
    finish(stream, hs)
}

/// Open the channel as the device that was connected to.
// Spec: tandem.SYN-7
pub async fn respond<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S, secret_hex: &str, flavour: &str) -> Result<Channel<S>, String> {
    let secret = unhex(secret_hex)?;
    let prologue = prologue(flavour);
    let mut hs = builder(&secret, &prologue)?.build_responder().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; NOISE_MAX];
    let msg = recv_frame(&mut stream).await?;
    hs.read_message(&msg, &mut buf).map_err(|e| format!("handshake: {e}"))?;
    let n = hs.write_message(&[], &mut buf).map_err(|e| e.to_string())?;
    send_frame(&mut stream, &buf[..n]).await?;
    let msg = recv_frame(&mut stream).await?;
    hs.read_message(&msg, &mut buf).map_err(|e| format!("handshake: {e}"))?;
    finish(stream, hs)
}

fn finish<S>(stream: S, hs: snow::HandshakeState) -> Result<Channel<S>, String> {
    let remote_key = hs.get_remote_static().map(hex).ok_or("the other device proved no key")?;
    let noise = hs.into_transport_mode().map_err(|e| e.to_string())?;
    Ok(Channel { stream, noise, remote_key })
}

impl<S: AsyncRead + AsyncWrite + Unpin> Channel<S> {
    pub async fn send(&mut self, msg: &Msg) -> Result<(), String> {
        let json = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
        let mut out = vec![0u8; NOISE_MAX];
        let chunks: Vec<&[u8]> = if json.is_empty() { vec![&[][..]] } else { json.chunks(CHUNK).collect() };
        let last = chunks.len() - 1;
        for (i, chunk) in chunks.into_iter().enumerate() {
            let mut plain = Vec::with_capacity(chunk.len() + 1);
            plain.push(u8::from(i == last));
            plain.extend_from_slice(chunk);
            let n = self.noise.write_message(&plain, &mut out).map_err(|e| e.to_string())?;
            send_frame(&mut self.stream, &out[..n]).await?;
        }
        Ok(())
    }

    pub async fn recv(&mut self) -> Result<Msg, String> {
        let mut json = Vec::new();
        let mut plain = vec![0u8; NOISE_MAX];
        loop {
            let frame = recv_frame(&mut self.stream).await?;
            let n = self.noise.read_message(&frame, &mut plain).map_err(|e| format!("channel: {e}"))?;
            let (flag, body) = plain[..n].split_first().ok_or("empty message")?;
            json.extend_from_slice(body);
            if json.len() > MESSAGE_MAX {
                return Err("message too long".into());
            }
            if *flag == 1 {
                break;
            }
        }
        serde_json::from_slice(&json).map_err(|e| format!("message: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    // Spec: tandem.SYN-7
    #[test]
    fn the_channel_is_encrypted_and_proves_each_key() {
        run(async {
            let (a_sec, a_pub) = generate_keys();
            let (b_sec, b_pub) = generate_keys();
            let (x, y) = tokio::io::duplex(1 << 20);
            let (ca, cb) = tokio::join!(initiate(x, &a_sec, "release"), respond(y, &b_sec, "release"));
            let (mut ca, mut cb) = (ca.unwrap(), cb.unwrap());
            assert_eq!(ca.remote_key, b_pub);
            assert_eq!(cb.remote_key, a_pub);
            // A message far longer than one Noise message arrives whole.
            let big = Msg::Changes {
                changes: (0..2000).map(|i| Change { tbl: "t".into(), pk: format!("[{i}]"), hlc: i, site: "s".into(), deleted: false, val: "x".repeat(100) }).collect(),
                upto: 7,
                more: false,
            };
            ca.send(&big).await.unwrap();
            assert_eq!(cb.recv().await.unwrap(), big);
            cb.send(&Msg::Bye).await.unwrap();
            assert_eq!(ca.recv().await.unwrap(), Msg::Bye);
        });
    }

    // Spec: tandem.SYN-19
    #[test]
    fn development_and_release_builds_cannot_open_a_channel() {
        run(async {
            let (a_sec, _) = generate_keys();
            let (b_sec, _) = generate_keys();
            let (x, y) = tokio::io::duplex(1 << 16);
            let (ca, cb) = tokio::join!(initiate(x, &a_sec, "dev"), respond(y, &b_sec, "release"));
            assert!(ca.is_err() || cb.is_err());
        });
    }
}
