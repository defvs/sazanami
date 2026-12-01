//! The tags snapshot blob (SPEC §5): `{v, files}` in deterministic CBOR (SPEC §5 "Encoding").
//!
//! A local encoder until `szn-model` has one (A3 owns the entry encoding); it is checked against the tags snapshot
//! vector of `tests/vectors/entries.json`, so replacing it changes no byte.

use szn_model::release::{Picture, TagsFile, TagsSnapshot};

/// The snapshot's CBOR bytes.
pub fn encode(t: &TagsSnapshot) -> Vec<u8> {
    let mut out = Vec::new();
    Value::Map(vec![("v", Value::Uint(t.v)), ("files", Value::Array(t.files.iter().map(file).collect()))])
        .write(&mut out);
    out
}

fn file(f: &TagsFile) -> Value<'_> {
    let mut m = Vec::new();
    if let Some(p) = &f.path {
        m.push(("path", Value::Text(p)));
    }
    if let Some(d) = f.disc {
        m.push(("disc", Value::Uint(d.into())));
    }
    if let Some(n) = f.n {
        m.push(("n", Value::Uint(n.into())));
    }
    m.push(("vendor", Value::Bytes(&f.vendor)));
    m.push(("comments", Value::Array(f.comments.iter().map(|c| Value::Bytes(c)).collect())));
    m.push(("pictures", Value::Array(f.pictures.iter().map(picture).collect())));
    if let Some(c) = &f.cuesheet {
        m.push(("cuesheet", Value::Bytes(c)));
    }
    Value::Map(m)
}

fn picture(p: &Picture) -> Value<'_> {
    Value::Map(vec![
        ("type", Value::Uint(p.picture_type.into())),
        ("mime", Value::Text(&p.mime)),
        ("desc", Value::Bytes(&p.desc)),
        ("width", Value::Uint(p.width.into())),
        ("height", Value::Uint(p.height.into())),
        ("depth", Value::Uint(p.depth.into())),
        ("colors", Value::Uint(p.colors.into())),
        ("blob", Value::Bytes(&p.blob.0)),
    ])
}

enum Value<'a> {
    Uint(u64),
    Bytes(&'a [u8]),
    Text(&'a str),
    Array(Vec<Value<'a>>),
    Map(Vec<(&'static str, Value<'a>)>),
}

impl Value<'_> {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Uint(n) => head(out, 0, *n),
            Value::Bytes(b) => {
                head(out, 2, b.len() as u64);
                out.extend_from_slice(b);
            }
            Value::Text(s) => {
                head(out, 3, s.len() as u64);
                out.extend_from_slice(s.as_bytes());
            }
            Value::Array(a) => {
                head(out, 4, a.len() as u64);
                for v in a {
                    v.write(out);
                }
            }
            Value::Map(m) => {
                // Keys sorted by their encoding: shorter first, then bytewise.
                let mut m: Vec<_> = m.iter().collect();
                m.sort_by(|a, b| (a.0.len(), a.0).cmp(&(b.0.len(), b.0)));
                head(out, 5, m.len() as u64);
                for (k, v) in m {
                    Value::Text(k).write(out);
                    v.write(out);
                }
            }
        }
    }
}

/// A major type and argument in the shortest form.
fn head(out: &mut Vec<u8>, major: u8, n: u64) {
    let m = major << 5;
    match n {
        0..=23 => out.push(m | n as u8),
        24..=0xFF => out.extend_from_slice(&[m | 24, n as u8]),
        0x100..=0xFFFF => {
            out.push(m | 25);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        0x1_0000..=0xFFFF_FFFF => {
            out.push(m | 26);
            out.extend_from_slice(&(n as u32).to_be_bytes());
        }
        _ => {
            out.push(m | 27);
            out.extend_from_slice(&n.to_be_bytes());
        }
    }
}
