//! Request signing for a Comlink that has `ACCESS_KEY` and `SECRET_KEY` set.
//!
//! The scheme is Comlink's own (its wiki, "HMAC signing"; its JavaScript client, `signPostRequest`).
//! The signature is HMAC-SHA256, keyed with the secret, over four pieces in this order: the request
//! time in milliseconds as sent in `X-Date`, the method, the path, and the MD5 of the body in hex.
//! Comlink recomputes it from the JSON it parsed, so the body must be sent exactly as
//! `JSON.stringify` would write it, which `serde_json::to_vec` does. Only `POST` requests are
//! signed, as in Comlink's own client.

use std::fmt::{self, Write as _};
use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit as _, Mac as _};
use md5::{Digest as _, Md5};
use sha2::Sha256;

/// The header carrying the time the request was signed, in milliseconds since the Unix epoch.
pub const DATE_HEADER: &str = "x-date";

#[derive(Clone)]
pub struct Signer {
    access_key: String,
    secret_key: String,
}

impl fmt::Debug for Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signer").field("access_key", &self.access_key).field("secret_key", &"<hidden>").finish()
    }
}

impl Signer {
    pub fn new(access_key: impl Into<String>, secret_key: impl Into<String>) -> Self {
        Self { access_key: access_key.into(), secret_key: secret_key.into() }
    }

    /// The `Authorization` header for one request signed at `request_time`.
    pub fn authorization(&self, request_time: &str, method: &str, path: &str, body: &[u8]) -> String {
        // HMAC takes a key of any length, so this cannot fail.
        let mut mac = Hmac::<Sha256>::new_from_slice(self.secret_key.as_bytes()).expect("HMAC accepts any key length");
        mac.update(request_time.as_bytes());
        mac.update(method.as_bytes());
        mac.update(path.as_bytes());
        mac.update(hex(&Md5::digest(body)).as_bytes());
        format!("HMAC-SHA256 Credential={},Signature={}", self.access_key, hex(&mac.finalize().into_bytes()))
    }

    /// The `X-Date` and `Authorization` values for a request signed now.
    pub fn sign_now(&self, method: &str, path: &str, body: &[u8]) -> (String, String) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis());
        let request_time = now.to_string();
        let authorization = self.authorization(&request_time, method, path, body);
        (request_time, authorization)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The expected values come from the signing steps of Comlink's JavaScript client, run in Node
    /// with the same keys, time, path and body.
    #[test]
    fn signatures_match_comlinks_own_client() {
        let signer = Signer::new("test-access", "test-secret");
        let empty = serde_json::to_vec(&json!({})).unwrap();
        assert_eq!(
            signer.authorization("1700000000000", "POST", "/metadata", &empty),
            "HMAC-SHA256 Credential=test-access,Signature=1c7a51d7873531ea74c1a38d68640371c018d6aa816ce29f1506f7853a3249fe",
        );
        let player = serde_json::to_vec(&json!({ "payload": { "allyCode": "123456789" }, "enums": false })).unwrap();
        assert_eq!(player, br#"{"payload":{"allyCode":"123456789"},"enums":false}"#, "as JSON.stringify writes it");
        assert_eq!(
            signer.authorization("1700000000000", "POST", "/player", &player),
            "HMAC-SHA256 Credential=test-access,Signature=aca7db5ef3e66963477ed668c20571d1881596617a16bac3442fa1c499828a97",
        );
    }

    #[test]
    fn a_signature_made_now_is_dated_in_milliseconds() {
        let signer = Signer::new("a", "s");
        let (request_time, authorization) = signer.sign_now("POST", "/metadata", b"{}");
        let millis: u128 = request_time.parse().unwrap();
        assert!(millis > 1_700_000_000_000, "milliseconds, not seconds: {millis}");
        assert_eq!(authorization, signer.authorization(&request_time, "POST", "/metadata", b"{}"));
    }

    #[test]
    fn the_secret_is_not_printed() {
        let shown = format!("{:?}", Signer::new("access", "very-secret"));
        assert!(shown.contains("access") && !shown.contains("very-secret"), "{shown}");
    }
}
