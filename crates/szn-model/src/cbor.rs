//! Deterministic CBOR as SPEC §5 restricts it, for entries, the tags snapshot and keep-list blobs.
//!
//! [`decode_strict`] reads bytes and checks every rule as it goes, so that a value comes back only for bytes that
//! [`encode`] would produce from it: definite lengths, shortest heads, text keys sorted by their encodings without
//! duplicates, no tags, floats or simple values other than `true` and `false`, valid UTF-8, nesting depth at most 16,
//! nothing after the top-level item. There is no separate re-encoding step; a property test checks that
//! `encode(decode_strict(b)) == b` for every accepted `b`.

use std::fmt;

/// Deepest allowed nesting of maps and arrays: the top-level item is depth 1.
pub const MAX_DEPTH: usize = 16;

/// A CBOR data item of the restricted model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// Major type 0.
    Uint(u64),
    /// Major type 1: the integer `-1 - n`.
    Nint(u64),
    /// Major type 2.
    Bytes(Vec<u8>),
    /// Major type 3.
    Text(String),
    /// Major type 4.
    Array(Vec<Value>),
    /// Major type 5 with text keys. [`encode`] sorts the keys; [`decode_strict`] returns them sorted.
    Map(Vec<(String, Value)>),
    /// `false` (0xf4) or `true` (0xf5).
    Bool(bool),
}

impl Value {
    /// A signed integer, when it is one and fits.
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Value::Uint(n) => i64::try_from(n).ok(),
            Value::Nint(n) => i64::try_from(n).ok().map(|n| -1 - n),
            _ => None,
        }
    }

    /// The integer value of a signed integer `n` (major type 0 or 1).
    pub fn int(n: i64) -> Value {
        if n >= 0 { Value::Uint(n as u64) } else { Value::Nint((-1 - n) as u64) }
    }

    /// A text value.
    pub fn text(s: impl Into<String>) -> Value {
        Value::Text(s.into())
    }

    /// A byte string value.
    pub fn bytes(b: impl Into<Vec<u8>>) -> Value {
        Value::Bytes(b.into())
    }
}

/// Why bytes fail the strict check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CborError {
    /// The bytes end inside an item.
    Truncated,
    /// Bytes follow the top-level item.
    TrailingBytes,
    /// An integer, length or simple value is not in its shortest form.
    NotShortest,
    /// An indefinite length (or a break byte).
    Indefinite,
    /// Additional information 28–30, which CBOR reserves.
    Reserved,
    /// A tag (major type 6).
    Tag,
    /// A float (half, single or double).
    Float,
    /// `null`.
    Null,
    /// `undefined`.
    Undefined,
    /// A simple value other than `true` and `false`.
    Simple,
    /// Text that is not valid UTF-8.
    InvalidUtf8,
    /// A map key that is not text.
    NonTextKey,
    /// A map key that is not greater than the one before it.
    UnsortedKeys,
    /// A map key equal to the one before it.
    DuplicateKey,
    /// Maps and arrays nested deeper than [`MAX_DEPTH`].
    TooDeep,
    /// More items than the caller allows ([`decode_strict_limited`]).
    TooManyItems,
}

impl fmt::Display for CborError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CborError::Truncated => "truncated",
            CborError::TrailingBytes => "trailing bytes",
            CborError::NotShortest => "integer or length not in shortest form",
            CborError::Indefinite => "indefinite length",
            CborError::Reserved => "reserved additional information",
            CborError::Tag => "tag",
            CborError::Float => "float",
            CborError::Null => "null",
            CborError::Undefined => "undefined",
            CborError::Simple => "simple value",
            CborError::InvalidUtf8 => "invalid UTF-8",
            CborError::NonTextKey => "map key not text",
            CborError::UnsortedKeys => "map keys not sorted",
            CborError::DuplicateKey => "duplicate map key",
            CborError::TooDeep => "nested deeper than 16",
            CborError::TooManyItems => "too many items",
        })
    }
}

impl std::error::Error for CborError {}

fn head(out: &mut Vec<u8>, major: u8, n: u64) {
    let m = major << 5;
    if n < 24 {
        out.push(m | n as u8);
    } else if n < 1 << 8 {
        out.extend([m | 24, n as u8]);
    } else if n < 1 << 16 {
        out.push(m | 25);
        out.extend((n as u16).to_be_bytes());
    } else if n < 1 << 32 {
        out.push(m | 26);
        out.extend((n as u32).to_be_bytes());
    } else {
        out.push(m | 27);
        out.extend(n.to_be_bytes());
    }
}

fn text_key(k: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(k.len() + 9);
    head(&mut out, 3, k.len() as u64);
    out.extend(k.as_bytes());
    out
}

fn encode_into(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Uint(n) => head(out, 0, *n),
        Value::Nint(n) => head(out, 1, *n),
        Value::Bytes(b) => {
            head(out, 2, b.len() as u64);
            out.extend(b);
        }
        Value::Text(s) => {
            head(out, 3, s.len() as u64);
            out.extend(s.as_bytes());
        }
        Value::Array(a) => {
            head(out, 4, a.len() as u64);
            a.iter().for_each(|x| encode_into(out, x));
        }
        Value::Map(m) => {
            let mut items: Vec<(Vec<u8>, &Value)> = m.iter().map(|(k, x)| (text_key(k), x)).collect();
            items.sort_by(|a, b| a.0.cmp(&b.0));
            debug_assert!(items.windows(2).all(|w| w[0].0 != w[1].0), "duplicate map key");
            head(out, 5, items.len() as u64);
            for (k, x) in items {
                out.extend(k);
                encode_into(out, x);
            }
        }
        Value::Bool(b) => out.push(if *b { 0xf5 } else { 0xf4 }),
    }
}

/// Deterministic encoding of `v`: shortest heads, definite lengths, map keys sorted by their encodings.
///
/// Map keys must be unique (checked in debug builds); the result is then accepted by [`decode_strict`] when the
/// nesting is at most [`MAX_DEPTH`].
pub fn encode(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(&mut out, v);
    out
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    /// Items that may still be read ([`decode_strict_limited`]).
    items_left: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], CborError> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len()).ok_or(CborError::Truncated)?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    /// Reads an initial byte and its argument; checks the shortest form. Returns (major, additional info, argument).
    fn head(&mut self) -> Result<(u8, u8, u64), CborError> {
        let b = self.take(1)?[0];
        let (major, ai) = (b >> 5, b & 0x1f);
        let n = match ai {
            0..=23 => ai as u64,
            24..=27 => {
                let width = 1usize << (ai - 24);
                let bytes = self.take(width)?;
                let n = bytes.iter().fold(0u64, |acc, &x| acc << 8 | x as u64);
                let min = match ai {
                    24 => 24,
                    25 => 1 << 8,
                    26 => 1 << 16,
                    _ => 1 << 32,
                };
                // Major type 7 uses 24 for a one-byte simple value and 25–27 for floats; those are refused by the
                // caller, so the shortest-form check here only matters for the other majors.
                if major != 7 && n < min {
                    return Err(CborError::NotShortest);
                }
                n
            }
            28..=30 => return Err(CborError::Reserved),
            _ => return Err(CborError::Indefinite),
        };
        Ok((major, ai, n))
    }

    fn len(&mut self, n: u64) -> Result<usize, CborError> {
        // Every byte string byte and every item takes at least one byte, so a length over what is left is truncated.
        usize::try_from(n).ok().filter(|&n| n <= self.remaining()).ok_or(CborError::Truncated)
    }

    /// Counts `n` items against the limit, before their memory is taken.
    fn count(&mut self, n: usize) -> Result<(), CborError> {
        self.items_left = self.items_left.checked_sub(n).ok_or(CborError::TooManyItems)?;
        Ok(())
    }

    fn item(&mut self, depth: usize) -> Result<Value, CborError> {
        self.count(1)?;
        let (major, ai, n) = self.head()?;
        Ok(match major {
            0 => Value::Uint(n),
            1 => Value::Nint(n),
            2 => {
                let len = self.len(n)?;
                Value::Bytes(self.take(len)?.to_vec())
            }
            3 => {
                let len = self.len(n)?;
                let s = std::str::from_utf8(self.take(len)?).map_err(|_| CborError::InvalidUtf8)?;
                Value::Text(s.to_string())
            }
            4 => {
                if depth > MAX_DEPTH {
                    return Err(CborError::TooDeep);
                }
                let len = self.len(n)?;
                if len > self.items_left {
                    return Err(CborError::TooManyItems);
                }
                let mut items = Vec::with_capacity(len);
                for _ in 0..len {
                    items.push(self.item(depth + 1)?);
                }
                Value::Array(items)
            }
            5 => {
                if depth > MAX_DEPTH {
                    return Err(CborError::TooDeep);
                }
                let len = self.len(n)?;
                if len.saturating_mul(2) > self.items_left {
                    return Err(CborError::TooManyItems);
                }
                let mut items: Vec<(String, Value)> = Vec::with_capacity(len);
                let mut prev: Option<&[u8]> = None;
                for _ in 0..len {
                    let start = self.pos;
                    let key = match self.item(depth + 1)? {
                        Value::Text(k) => k,
                        _ => return Err(CborError::NonTextKey),
                    };
                    let encoded = &self.data[start..self.pos];
                    if let Some(p) = prev {
                        match p.cmp(encoded) {
                            std::cmp::Ordering::Less => {}
                            std::cmp::Ordering::Equal => return Err(CborError::DuplicateKey),
                            std::cmp::Ordering::Greater => return Err(CborError::UnsortedKeys),
                        }
                    }
                    prev = Some(encoded);
                    items.push((key, self.item(depth + 1)?));
                }
                Value::Map(items)
            }
            6 => return Err(CborError::Tag),
            _ => match ai {
                20 => Value::Bool(false),
                21 => Value::Bool(true),
                22 => return Err(CborError::Null),
                23 => return Err(CborError::Undefined),
                25..=27 => return Err(CborError::Float),
                _ => return Err(CborError::Simple),
            },
        })
    }
}

/// Decodes `data` as one deterministic CBOR item under the rules of SPEC §5, or says which rule it breaks first.
pub fn decode_strict(data: &[u8]) -> Result<Value, CborError> {
    decode_strict_limited(data, usize::MAX)
}

/// [`decode_strict`] of at most `max_items` items (every item counts: each array element, each map key and value,
/// and the arrays and maps themselves), refused before the memory of the items over it is taken: a blob of `n` bytes
/// could otherwise take about 32 × `n` bytes once decoded.
pub fn decode_strict_limited(data: &[u8], max_items: usize) -> Result<Value, CborError> {
    let mut r = Reader { data, pos: 0, items_left: max_items };
    let v = r.item(1)?;
    if r.remaining() != 0 {
        return Err(CborError::TrailingBytes);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(v: &Value) {
        let b = encode(v);
        assert_eq!(&decode_strict(&b).unwrap(), v, "{}", hex::encode(&b));
    }

    #[test]
    fn heads() {
        for n in [0, 23, 24, 255, 256, 65535, 65536, u32::MAX as u64, u32::MAX as u64 + 1, u64::MAX] {
            rt(&Value::Uint(n));
            rt(&Value::Nint(n));
        }
        assert_eq!(encode(&Value::Uint(24)), [0x18, 24]);
        assert_eq!(encode(&Value::int(-472)), [0x39, 0x01, 0xd7]);
        assert_eq!(Value::int(-472).as_i64(), Some(-472));
        assert_eq!(decode_strict(&[0x18, 23]), Err(CborError::NotShortest));
        assert_eq!(decode_strict(&[0x19, 0, 255]), Err(CborError::NotShortest));
        assert_eq!(decode_strict(&[0x1a, 0, 0, 255, 255]), Err(CborError::NotShortest));
        assert_eq!(decode_strict(&[0x1b, 0, 0, 0, 0, 255, 255, 255, 255]), Err(CborError::NotShortest));
        assert_eq!(decode_strict(&[0x1c]), Err(CborError::Reserved));
        assert_eq!(decode_strict(&[0x1f]), Err(CborError::Indefinite));
        assert_eq!(decode_strict(&[0xff]), Err(CborError::Indefinite));
        assert_eq!(decode_strict(&[0xf8, 0x20]), Err(CborError::Simple));
        assert_eq!(decode_strict(&[0xe0]), Err(CborError::Simple));
        assert_eq!(decode_strict(&[0xfa, 0, 0, 0, 0]), Err(CborError::Float));
        assert_eq!(decode_strict(&[]), Err(CborError::Truncated));
        assert_eq!(decode_strict(&[0x5b, 0xff, 0, 0, 0, 0, 0, 0, 0]), Err(CborError::Truncated));
        assert_eq!(decode_strict(&[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]), Err(CborError::Truncated));
    }

    #[test]
    fn maps() {
        let m = Value::Map(vec![
            ("bb".into(), Value::Bool(true)),
            ("a".into(), Value::Array(vec![Value::text("x"), Value::bytes([1, 2])])),
            ("c".into(), Value::Map(vec![])),
        ]);
        let b = encode(&m);
        let Value::Map(back) = decode_strict(&b).unwrap() else { panic!() };
        let keys: Vec<&str> = back.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["a", "c", "bb"]);
        // {"b": 1, "a": 2}
        assert_eq!(decode_strict(&[0xa2, 0x61, b'b', 1, 0x61, b'a', 2]), Err(CborError::UnsortedKeys));
        assert_eq!(decode_strict(&[0xa2, 0x61, b'a', 1, 0x61, b'a', 2]), Err(CborError::DuplicateKey));
        assert_eq!(decode_strict(&[0xa1, 0x01, 0x02]), Err(CborError::NonTextKey));
    }

    #[test]
    fn item_limit() {
        let v = Value::Map(vec![("a".into(), Value::Array(vec![Value::Uint(1), Value::Uint(2)]))]);
        let b = encode(&v);
        assert_eq!(decode_strict_limited(&b, 5), Ok(v.clone()));
        assert_eq!(decode_strict_limited(&b, 4), Err(CborError::TooManyItems));
        assert_eq!(decode_strict(&b), Ok(v));
        // An array head announcing more items than allowed is refused before they are read.
        let mut big = vec![0x9a, 0, 0x10, 0, 0];
        big.resize(5 + (1 << 20), 0x80);
        assert_eq!(decode_strict_limited(&big, 1000), Err(CborError::TooManyItems));
        assert!(decode_strict(&big).is_ok());
    }

    #[test]
    fn depth() {
        let nested = |d: usize| {
            let mut v = Value::Array(vec![]);
            for _ in 1..d {
                v = Value::Array(vec![v]);
            }
            v
        };
        rt(&nested(MAX_DEPTH));
        assert_eq!(decode_strict(&encode(&nested(MAX_DEPTH + 1))), Err(CborError::TooDeep));
        // A very deep input stops at the limit instead of recursing.
        let deep = vec![0x81; 100_000];
        assert_eq!(decode_strict(&deep), Err(CborError::TooDeep));
    }
}
