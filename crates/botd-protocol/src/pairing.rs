//! Pairing over TCP: certificate fingerprints, codes, proofs and the
//! pairing URI, as `docs/specs/wire/tcp.md` defines them.

use std::fmt::{self, Write as _};

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// The characters a pairing code is made of.
pub const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// How many characters a code has, without its separators.
pub const CODE_LENGTH: usize = 16;
/// The scheme of a pairing URI.
pub const URI_SCHEME: &str = "botd-pair";

/// The SHA-256 of a certificate's DER bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    /// The fingerprint of the certificate `der`.
    pub fn of(der: &[u8]) -> Self {
        Self(Sha256::digest(der).into())
    }

    /// 64 hexadecimal digits, of either case.
    pub fn parse(hex: &str) -> Option<Self> {
        if hex.len() != 64 || !hex.is_ascii() {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (byte, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks(2)) {
            let pair = std::str::from_utf8(pair).ok()?;
            *byte = u8::from_str_radix(pair, 16).ok()?;
        }
        Some(Self(bytes))
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

/// Which side a proof is from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Client,
    Server,
}

/// A code as a person shows it: four groups of four joined by `-`. `raw`
/// is [`CODE_LENGTH`] characters of [`CODE_ALPHABET`].
pub fn show_code(raw: &str) -> String {
    let mut shown = String::with_capacity(raw.len() + 3);
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            shown.push('-');
        }
        shown.push(c);
    }
    shown
}

/// A code as a proof takes it: upper-cased, `-` and spaces removed, `O`
/// read as `0`, and `I` and `L` as `1`. `None` when what is left is not a
/// code.
pub fn normalize_code(code: &str) -> Option<String> {
    let normal: String = code
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    (normal.len() == CODE_LENGTH && normal.bytes().all(|b| CODE_ALPHABET.contains(&b)))
        .then_some(normal)
}

/// The proof of `side` that it knows the normalized `code`, for the
/// certificate with `fingerprint`: lowercase hex of HMAC-SHA256 keyed with
/// the code over `botd-pair-client:` or `botd-pair-server:` and the
/// fingerprint's 32 bytes.
pub fn proof(code: &str, fingerprint: &Fingerprint, side: Side) -> String {
    hex(&mac(code, fingerprint, side).finalize().into_bytes())
}

/// Whether `proof` is the proof of `side`, compared in constant time.
pub fn verify(code: &str, fingerprint: &Fingerprint, side: Side, proof: &str) -> bool {
    let Some(bytes) = (proof.len() == 64)
        .then(|| Fingerprint::parse(proof))
        .flatten()
    else {
        return false;
    };
    mac(code, fingerprint, side).verify_slice(&bytes.0).is_ok()
}

fn mac(code: &str, fingerprint: &Fingerprint, side: Side) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(code.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(match side {
        Side::Client => b"botd-pair-client:",
        Side::Server => b"botd-pair-server:",
    });
    mac.update(&fingerprint.0);
    mac
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// A pairing URI: `botd-pair://<host>:<port>?code=<code>&fp=<hex>&name=<name>`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PairingUri {
    /// `host:port`.
    pub address: String,
    /// The code as it was written.
    pub code: String,
    pub fingerprint: Option<Fingerprint>,
    /// The server's name.
    pub name: Option<String>,
}

impl PairingUri {
    /// Reads a pairing URI. The message says what is wrong.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let rest = text
            .strip_prefix(URI_SCHEME)
            .and_then(|r| r.strip_prefix("://"))
            .ok_or_else(|| format!("a pairing URI starts with `{URI_SCHEME}://`"))?;
        let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
        let address = address.trim_end_matches('/');
        let port_ok = address
            .rsplit_once(':')
            .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
        if !port_ok {
            return Err(format!("`{address}` is not a `host:port`"));
        }
        let (mut code, mut fingerprint, mut name) = (None, None, None);
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = unescape(value);
            match key {
                "code" => code = Some(value),
                "fp" => {
                    fingerprint = Some(Fingerprint::parse(&value).ok_or_else(|| {
                        "`fp` is not a fingerprint of 64 hexadecimal digits".to_owned()
                    })?);
                }
                "name" if !value.is_empty() => name = Some(value),
                _ => {}
            }
        }
        let code = code.ok_or_else(|| "the pairing URI has no `code`".to_owned())?;
        if normalize_code(&code).is_none() {
            return Err(format!("`{code}` is not a pairing code"));
        }
        Ok(Self {
            address: address.to_owned(),
            code,
            fingerprint,
            name,
        })
    }
}

impl fmt::Display for PairingUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{URI_SCHEME}://{}?code={}", self.address, self.code)?;
        if let Some(fingerprint) = &self.fingerprint {
            write!(f, "&fp={fingerprint}")?;
        }
        if let Some(name) = &self.name {
            write!(f, "&name={}", escape(name))?;
        }
        Ok(())
    }
}

/// Percent-escapes what is not unreserved in a URI.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(byte) = decoded {
            out.push(byte);
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_normalized_the_way_a_person_might_type_it() {
        let code = "7KQ2M9XD4TRBHC0W";
        assert_eq!(show_code(code), "7KQ2-M9XD-4TRB-HC0W");
        assert_eq!(normalize_code("7kq2-m9xd 4trb-hcOw").as_deref(), Some(code));
        assert_eq!(
            normalize_code("lI00-0000-0000-0000").as_deref(),
            Some("1100000000000000")
        );
        assert_eq!(normalize_code("7KQ2-M9XD-4TRB"), None);
        assert_eq!(normalize_code("UUUU-UUUU-UUUU-UUUU"), None);
    }

    #[test]
    fn the_proofs_of_the_two_sides_differ_and_cover_the_certificate() {
        let code = "7KQ2M9XD4TRBHC0W";
        let seen = Fingerprint::of(b"the server's certificate");
        let other = Fingerprint::of(b"a certificate in the middle");
        let client = proof(code, &seen, Side::Client);
        assert_eq!(client.len(), 64);
        assert!(verify(code, &seen, Side::Client, &client));
        assert!(!verify(code, &seen, Side::Server, &client));
        assert!(!verify(code, &other, Side::Client, &client));
        assert!(!verify("7KQ2M9XD4TRBHC0X", &seen, Side::Client, &client));
        assert!(!verify(code, &seen, Side::Client, "nope"));
    }

    #[test]
    fn a_proof_is_hmac_sha256_over_the_side_and_the_fingerprint_bytes() {
        // Computed independently: python3 -c 'import hmac,hashlib;
        // fp=bytes(32); print(hmac.new(b"0000000000000000",
        // b"botd-pair-client:"+fp, hashlib.sha256).hexdigest())'
        let zero = Fingerprint([0; 32]);
        assert_eq!(
            proof("0000000000000000", &zero, Side::Client),
            "e0a034ab68d8de18845420085db7295abcc835c4d7d993312ffcc2c90263e33c"
        );
    }

    #[test]
    fn a_pairing_uri_reads_back_what_it_wrote() {
        let uri = PairingUri {
            address: "nas.tailnet.ts.net:7443".to_owned(),
            code: "7KQ2-M9XD-4TRB-HC0W".to_owned(),
            fingerprint: Some(Fingerprint::of(b"cert")),
            name: Some("my nas".to_owned()),
        };
        let text = uri.to_string();
        assert!(
            text.starts_with("botd-pair://nas.tailnet.ts.net:7443?code=7KQ2-M9XD-4TRB-HC0W&fp=")
        );
        assert!(text.ends_with("&name=my%20nas"));
        assert_eq!(PairingUri::parse(&text), Ok(uri));
        assert!(PairingUri::parse("https://nas:7443?code=x").is_err());
        assert!(PairingUri::parse("botd-pair://nas?code=7KQ2-M9XD-4TRB-HC0W").is_err());
        assert!(PairingUri::parse("botd-pair://nas:7443?fp=00").is_err());
        let bare = PairingUri::parse("botd-pair://[::1]:7443?code=7KQ2M9XD4TRBHC0W").unwrap();
        assert_eq!(bare.address, "[::1]:7443");
        assert_eq!(bare.fingerprint, None);
    }
}
