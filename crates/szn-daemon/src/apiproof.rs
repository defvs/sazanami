//! Request and answer proofs of the local API (SPEC §10, Local API): the `szn` command and the app never send the
//! API token. Each request carries a proof made with a key derived from the token, over the daemon's instance (a
//! random value the daemon writes to `api.json` at each start), the time, a fresh nonce, the method, the Host header
//! and the path with its query; the daemon answers with a proof over that request proof and the status, and the
//! client takes no answer without it. A program that listens on the port of a daemon that died gets nothing it can
//! use to reach a daemon, and cannot answer in the daemon's name.

/// The `Authorization` scheme of a request proof: `SznProof t=<ms>,n=<nonce>,p=<proof>`.
pub const SCHEME: &str = "SznProof";

/// The answer header that carries the daemon's proof.
pub const ANSWER_HEADER: &str = "szn-answer";

/// How far a request's time may be from the daemon's clock.
pub const WINDOW_MS: u64 = 5 * 60 * 1000;

/// The keys derived from the token: one for request proofs, one for answer proofs.
pub struct Keys {
    request: [u8; 32],
    answer: [u8; 32],
}

/// The parts of a request proof header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    /// The client's time, in ms since the Unix epoch.
    pub t: u64,
    /// A fresh random value.
    pub nonce: [u8; 16],
    /// The proof.
    pub proof: [u8; 32],
}

impl Keys {
    /// The keys of a token (as stored in `api.token`, surrounding white space ignored).
    pub fn new(token: &str) -> Self {
        let t = token.trim().as_bytes();
        Self {
            request: blake3::derive_key("sazanami local API 2026 request proof", t),
            answer: blake3::derive_key("sazanami local API 2026 answer proof", t),
        }
    }

    /// The proof of a request: `instance` from `api.json`, `host` the Host header sent, `target` the path and query.
    pub fn request(
        &self,
        instance: &str,
        t: u64,
        nonce: &[u8; 16],
        method: &str,
        host: &str,
        target: &str,
    ) -> [u8; 32] {
        let mut h = blake3::Hasher::new_keyed(&self.request);
        for part in [instance.as_bytes(), t.to_string().as_bytes(), &hex::encode(nonce).into_bytes(), method.as_bytes()]
        {
            field(&mut h, part);
        }
        field(&mut h, host.to_ascii_lowercase().as_bytes());
        field(&mut h, target.as_bytes());
        *h.finalize().as_bytes()
    }

    /// Whether a claim is a proof of this request (its time and nonce are checked apart).
    pub fn verify(&self, c: &Claim, instance: &str, method: &str, host: &str, target: &str) -> bool {
        // `blake3::Hash` compares in constant time.
        blake3::Hash::from(self.request(instance, c.t, &c.nonce, method, host, target)) == blake3::Hash::from(c.proof)
    }

    /// The daemon's proof of an answer to a request with proof `request`.
    pub fn answer(&self, request: &[u8; 32], status: u16) -> [u8; 32] {
        let mut h = blake3::Hasher::new_keyed(&self.answer);
        h.update(request);
        h.update(&status.to_be_bytes());
        *h.finalize().as_bytes()
    }

    /// Whether an answer header value proves an answer to a request with proof `request`.
    pub fn answer_ok(&self, request: &[u8; 32], status: u16, header: &str) -> bool {
        let mut got = [0u8; 32];
        hex::decode_to_slice(header.trim(), &mut got).is_ok()
            && blake3::Hash::from(got) == blake3::Hash::from(self.answer(request, status))
    }
}

/// Length-prefixed, so that no two different requests hash the same parts.
fn field(h: &mut blake3::Hasher, b: &[u8]) {
    h.update(&(b.len() as u64).to_be_bytes());
    h.update(b);
}

/// The `Authorization` header value of a claim.
pub fn header(c: &Claim) -> String {
    format!("{SCHEME} t={},n={},p={}", c.t, hex::encode(c.nonce), hex::encode(c.proof))
}

/// Reads an `Authorization` header value of the proof scheme; `None` when it is not one or is malformed.
pub fn parse(value: &str) -> Option<Claim> {
    let rest = value.strip_prefix(SCHEME)?.strip_prefix(' ')?;
    let (mut t, mut nonce, mut proof) = (None, None, None);
    for part in rest.split(',') {
        let (k, v) = part.trim().split_once('=')?;
        match k {
            "t" if t.is_none() && !v.is_empty() && v.len() <= 20 && v.bytes().all(|b| b.is_ascii_digit()) => {
                t = Some(v.parse().ok()?)
            }
            "n" if nonce.is_none() => {
                let mut b = [0u8; 16];
                hex::decode_to_slice(v, &mut b).ok()?;
                nonce = Some(b);
            }
            "p" if proof.is_none() => {
                let mut b = [0u8; 32];
                hex::decode_to_slice(v, &mut b).ok()?;
                proof = Some(b);
            }
            _ => return None,
        }
    }
    Some(Claim { t: t?, nonce: nonce?, proof: proof? })
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proofs() {
        let k = Keys::new("a".repeat(64).as_str());
        let n = [7u8; 16];
        let p = k.request("i1", 1000, &n, "GET", "127.0.0.1:7740", "/api/status");
        let c = Claim { t: 1000, nonce: n, proof: p };
        assert_eq!(parse(&header(&c)), Some(c.clone()));
        assert!(k.verify(&c, "i1", "GET", "127.0.0.1:7740", "/api/status"));
        assert!(k.verify(&c, "i1", "GET", "127.0.0.1:7740".to_uppercase().as_str(), "/api/status"), "Host case");
        for (i, m, h, t) in [
            ("i2", "GET", "127.0.0.1:7740", "/api/status"),
            ("i1", "POST", "127.0.0.1:7740", "/api/status"),
            ("i1", "GET", "127.0.0.1:7741", "/api/status"),
            ("i1", "GET", "127.0.0.1:7740", "/api/status?x=1"),
        ] {
            assert!(!k.verify(&c, i, m, h, t), "{i} {m} {h} {t}");
        }
        assert!(!Keys::new("b").verify(&c, "i1", "GET", "127.0.0.1:7740", "/api/status"));
        let a = hex::encode(k.answer(&p, 200));
        assert!(k.answer_ok(&p, 200, &a));
        assert!(!k.answer_ok(&p, 404, &a));
        assert!(!Keys::new("b").answer_ok(&p, 200, &a));
        assert!(!k.answer_ok(&p, 200, "00"));
        for bad in ["SznProof t=1", "Bearer x", "SznProof t=1,n=00,p=00", "SznProof t=x,n=,p=", ""] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
