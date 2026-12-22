//! Name templates and file selection for `szn get` (SPEC §10, Downloads).
//!
//! A template gives each track file's path below the output folder, without its extension:
//! `%label%/%artist% - %album%/%tracknum%. %track%`. Placeholders are case-insensitive; `[...]` is dropped when a
//! placeholder directly inside it is empty; `/` and `\` separate folders; text between single quotes is literal
//! (`''` is a quote). A value never makes a folder: each component is mapped by the name mapping of SPEC §10, which
//! turns a `/` or `\` in a value into its full-width form. Components left empty are dropped.

use encoding_rs::SHIFT_JIS;
use szn_model::{Release, Track};

/// A placeholder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    /// `%artist%`: the track's artist.
    Artist,
    /// `%albumartist%`.
    AlbumArtist,
    /// `%album%`.
    Album,
    /// `%track%`: the track's title.
    Track,
    /// `%tracknum%`: the track number, at least 2 digits.
    TrackNum,
    /// `%disc%`: the disc number.
    Disc,
    /// `%label%`.
    Label,
    /// `%catalog%`.
    Catalog,
    /// `%date%`.
    Date,
    /// `%year%`: the first four digits of the date.
    Year,
}

impl Field {
    /// Every placeholder.
    pub const ALL: [Field; 10] = [
        Field::Artist,
        Field::AlbumArtist,
        Field::Album,
        Field::Track,
        Field::TrackNum,
        Field::Disc,
        Field::Label,
        Field::Catalog,
        Field::Date,
        Field::Year,
    ];

    /// The name between the `%`.
    pub const fn name(self) -> &'static str {
        match self {
            Field::Artist => "artist",
            Field::AlbumArtist => "albumartist",
            Field::Album => "album",
            Field::Track => "track",
            Field::TrackNum => "tracknum",
            Field::Disc => "disc",
            Field::Label => "label",
            Field::Catalog => "catalog",
            Field::Date => "date",
            Field::Year => "year",
        }
    }

    /// Whether a folder named from this value belongs to one album (its extras go there by default).
    const fn names_album(self) -> bool {
        matches!(self, Field::Album | Field::Catalog)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Sep,
    Field(Field),
    Optional(Vec<Part>),
}

/// A parsed name template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    text: String,
    parts: Vec<Part>,
}

/// The values of one track's placeholders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values([String; 10]);

impl Values {
    /// A value.
    pub fn get(&self, f: Field) -> &str {
        &self.0[f as usize]
    }

    /// Sets a value.
    pub fn set(&mut self, f: Field, v: impl Into<String>) {
        self.0[f as usize] = v.into();
    }
}

/// One track's path as a template renders it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
    /// The folders, mapped, without the empty ones; each with whether `%album%` or `%catalog%` put text in it.
    pub folders: Vec<(String, bool)>,
    /// The file name without its extension, mapped and short enough for `.flac`; empty when nothing is left.
    pub stem: String,
}

impl Template {
    /// Parses a template; the error says what is wrong.
    pub fn parse(text: &str) -> Result<Self, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        let parts = parse_parts(&chars, &mut at, false)?;
        Ok(Self { text: text.to_string(), parts })
    }

    /// The template as given.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the template names a placeholder.
    pub fn uses(&self, f: Field) -> bool {
        fn find(parts: &[Part], f: Field) -> bool {
            parts.iter().any(|p| match p {
                Part::Field(x) => *x == f,
                Part::Optional(inner) => find(inner, f),
                _ => false,
            })
        }
        find(&self.parts, f)
    }

    /// Renders one track's path.
    pub fn render(&self, values: &Values) -> Rendered {
        let mut toks = Vec::new();
        render_parts(&self.parts, values, &mut toks);
        let mut comps: Vec<(String, bool)> = vec![(String::new(), false)];
        for t in toks {
            match t {
                Tok::Sep => comps.push((String::new(), false)),
                Tok::Text(s, album) => {
                    let c = comps.last_mut().expect("one component");
                    c.0.push_str(&s);
                    c.1 |= album && !s.is_empty();
                }
            }
        }
        let (stem, _) = comps.pop().expect("one component");
        // Mapped as file names are: a name starting with `.` is not left hidden.
        let folders = comps
            .into_iter()
            .filter(|(c, _)| !blank(c))
            .map(|(c, album)| (crate::rebuild::component("", &c, ""), album))
            .collect();
        let stem = if blank(&stem) { String::new() } else { crate::rebuild::component("", &stem, ".flac") };
        let stem = stem.strip_suffix(".flac").map(str::to_string).unwrap_or(stem);
        Rendered { folders, stem }
    }
}

/// Whether the name mapping would leave nothing of `s` (only control characters, dots and spaces).
fn blank(s: &str) -> bool {
    s.chars().all(|c| c < '\u{20}' || c == '\u{7f}' || c == '.' || c == ' ')
}

fn parse_parts(chars: &[char], at: &mut usize, inside: bool) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, parts: &mut Vec<Part>| {
        if !text.is_empty() {
            parts.push(Part::Text(std::mem::take(text)));
        }
    };
    while *at < chars.len() {
        let c = chars[*at];
        *at += 1;
        match c {
            '%' => {
                let start = *at;
                while *at < chars.len() && chars[*at] != '%' {
                    *at += 1;
                }
                if *at == chars.len() {
                    return Err("a % without its closing %".into());
                }
                let name: String = chars[start..*at].iter().collect();
                *at += 1;
                let f = Field::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(&name)).ok_or_else(|| {
                    let known: Vec<String> = Field::ALL.iter().map(|f| format!("%{}%", f.name())).collect();
                    format!("unknown placeholder %{name}%; the placeholders are {}", known.join(" "))
                })?;
                flush(&mut text, &mut parts);
                parts.push(Part::Field(f));
            }
            '[' => {
                flush(&mut text, &mut parts);
                parts.push(Part::Optional(parse_parts(chars, at, true)?));
            }
            ']' if inside => {
                flush(&mut text, &mut parts);
                return Ok(parts);
            }
            ']' => return Err("a ] without its [".into()),
            '\'' => {
                if chars.get(*at) == Some(&'\'') {
                    text.push('\'');
                    *at += 1;
                    continue;
                }
                loop {
                    match chars.get(*at) {
                        None => return Err("a ' without its closing '".into()),
                        Some('\'') if chars.get(*at + 1) == Some(&'\'') => {
                            text.push('\'');
                            *at += 2;
                        }
                        Some('\'') => {
                            *at += 1;
                            break;
                        }
                        Some(&c) => {
                            text.push(c);
                            *at += 1;
                        }
                    }
                }
            }
            '/' | '\\' => {
                flush(&mut text, &mut parts);
                parts.push(Part::Sep);
            }
            c => text.push(c),
        }
    }
    if inside {
        return Err("a [ without its ]".into());
    }
    flush(&mut text, &mut parts);
    Ok(parts)
}

enum Tok {
    Text(String, bool),
    Sep,
}

/// Renders `parts` into `out`; false when a placeholder directly in them is empty.
fn render_parts(parts: &[Part], values: &Values, out: &mut Vec<Tok>) -> bool {
    let mut full = true;
    for p in parts {
        match p {
            Part::Text(t) => out.push(Tok::Text(t.clone(), false)),
            Part::Sep => out.push(Tok::Sep),
            Part::Field(f) => {
                let v = values.get(*f);
                if v.is_empty() {
                    full = false;
                } else {
                    out.push(Tok::Text(v.to_string(), f.names_album()));
                }
            }
            Part::Optional(inner) => {
                let mut sub = Vec::new();
                if render_parts(inner, values, &mut sub) {
                    out.extend(sub);
                }
            }
        }
    }
    full
}

/// A comment value as text: UTF-8, else Shift_JIS when it decodes, else UTF-8 with replacement characters.
fn text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => match SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes) {
            Some(s) => s.into_owned(),
            None => String::from_utf8_lossy(bytes).into_owned(),
        },
    }
}

/// The values of the comments named `key` (any case), non-empty, joined with ", ".
fn joined(comments: &[Vec<u8>], keys: &[&str]) -> Option<String> {
    for key in keys {
        let vals: Vec<String> = comments
            .iter()
            .filter_map(|c| {
                let eq = c.iter().position(|&b| b == b'=')?;
                c[..eq].eq_ignore_ascii_case(key.as_bytes()).then(|| text(&c[eq + 1..]))
            })
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
        if !vals.is_empty() {
            return Some(vals.join(", "));
        }
    }
    None
}

/// A `TRACKNUMBER` or `DISCNUMBER` value without its total (`3/12`), as a number padded to `width` digits when it
/// is one.
fn number(v: &str, width: usize) -> String {
    let v = v.split('/').next().unwrap_or("").trim();
    match v.parse::<u64>() {
        Ok(n) if v.bytes().all(|b| b.is_ascii_digit()) => format!("{n:0width$}"),
        _ => v.to_string(),
    }
}

/// The first four digits in a row of a date.
fn year(date: &str) -> String {
    let b = date.as_bytes();
    (0..b.len().saturating_sub(3))
        .find(|&i| b[i..i + 4].iter().all(u8::is_ascii_digit))
        .map(|i| date[i..i + 4].to_string())
        .unwrap_or_default()
}

/// The values of a track: from its file's comments (the tags snapshot, with corrections when applied), else from the
/// record. For a track of an image file, whose comments are the image's, the title and number come from the record.
pub fn track_values(release: &Release, disc: u32, track: &Track, comments: &[Vec<u8>], image: bool) -> Values {
    let mut v = Values::default();
    let opt = |o: &Option<String>| o.clone().unwrap_or_default();
    v.set(Field::Artist, joined(comments, &["ARTIST"]).or(track.artist.clone()).unwrap_or(release.artist.clone()));
    v.set(Field::AlbumArtist, joined(comments, &["ALBUMARTIST", "ALBUM ARTIST"]).unwrap_or(release.artist.clone()));
    v.set(Field::Album, joined(comments, &["ALBUM"]).unwrap_or(release.title.clone()));
    let title = if image { None } else { joined(comments, &["TITLE"]) };
    v.set(Field::Track, title.unwrap_or(opt(&track.title)));
    let n = if image { None } else { joined(comments, &["TRACKNUMBER"]) };
    v.set(Field::TrackNum, number(&n.unwrap_or(track.n.to_string()), 2));
    let d = joined(comments, &["DISCNUMBER"]).map(|d| number(&d, 1));
    v.set(Field::Disc, d.unwrap_or(if release.discs.len() > 1 { disc.to_string() } else { String::new() }));
    v.set(Field::Label, joined(comments, &["LABEL", "ORGANIZATION", "PUBLISHER"]).unwrap_or(opt(&release.label)));
    v.set(Field::Catalog, joined(comments, &["CATALOGNUMBER", "CATALOG"]).unwrap_or(opt(&release.catalog)));
    let date = joined(comments, &["DATE", "YEAR"]).unwrap_or(opt(&release.date));
    v.set(Field::Year, year(&date));
    v.set(Field::Date, date);
    v
}

/// Whether a release path matches a `--skip` pattern. A pattern without `/` is matched against each component (the
/// file name or a folder), one with `/` against the path and each folder above it; `*` matches any characters but
/// `/`, `**` any characters, `?` one character; case is ignored. A matched folder skips everything in it.
pub fn skip_matches(pattern: &str, path: &str) -> bool {
    let p: Vec<char> = pattern.trim_end_matches('/').to_lowercase().chars().collect();
    let path = path.to_lowercase();
    if p.contains(&'/') {
        let mut ends: Vec<usize> = path.match_indices('/').map(|(i, _)| i).collect();
        ends.push(path.len());
        ends.into_iter().any(|e| glob(&p, &path[..e].chars().collect::<Vec<_>>()))
    } else {
        path.split('/').any(|c| glob(&p, &c.chars().collect::<Vec<_>>()))
    }
}

fn glob(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') if p.get(1) == Some(&'*') => (0..=s.len()).any(|i| glob(&p[2..], &s[i..])),
        Some('*') => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != '/').any(|i| glob(&p[1..], &s[i..])),
        Some('?') => s.first().is_some_and(|&c| c != '/') && glob(&p[1..], &s[1..]),
        Some(&c) => s.first() == Some(&c) && glob(&p[1..], &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(pairs: &[(Field, &str)]) -> Values {
        let mut v = Values::default();
        for (f, s) in pairs {
            v.set(*f, *s);
        }
        v
    }

    fn path(r: &Rendered) -> String {
        let mut p: Vec<&str> = r.folders.iter().map(|f| f.0.as_str()).collect();
        p.push(&r.stem);
        p.join("/")
    }

    #[test]
    fn parse_errors() {
        for (t, want) in [
            ("%artist", "closing %"),
            ("%nope%", "unknown placeholder %nope%"),
            ("[%artist%", "without its ]"),
            ("a]b", "without its ["),
            ("'open", "closing '"),
            ("%%", "unknown placeholder %%"),
        ] {
            let e = Template::parse(t).unwrap_err();
            assert!(e.contains(want), "{t}: {e}");
        }
        assert!(Template::parse("%ARTIST%/%TrackNum%").is_ok());
    }

    #[test]
    fn brackets_and_empty_values() {
        let t = Template::parse("[%label%/]%artist% - %album%/%tracknum%. %track%").unwrap();
        let mut v = vals(&[
            (Field::Artist, "Some Band"),
            (Field::Album, "First Light"),
            (Field::TrackNum, "03"),
            (Field::Track, "Opening"),
        ]);
        let r = t.render(&v);
        assert_eq!(path(&r), "Some Band - First Light/03. Opening");
        assert_eq!(r.folders, [("Some Band - First Light".to_string(), true)]);
        v.set(Field::Label, "Tiny Label");
        let r = t.render(&v);
        assert_eq!(path(&r), "Tiny Label/Some Band - First Light/03. Opening");
        assert_eq!(r.folders[0], ("Tiny Label".to_string(), false));

        // Outside brackets an empty value gives nothing; a folder left empty is dropped.
        let t = Template::parse("%label%/%artist% - %album%/%track%").unwrap();
        let r = t.render(&vals(&[(Field::Album, "X"), (Field::Track, "Y")]));
        assert_eq!(path(&r), " - X/Y");
        let r = t.render(&vals(&[(Field::Track, "Y")]));
        assert_eq!(r.folders, [(" -".to_string(), false)]);

        // A bracket is dropped when any placeholder directly in it is empty; nested ones on their own.
        let t = Template::parse("%album%[ (%date%, %label%)][ '['%catalog%']']").unwrap();
        let r = t.render(&vals(&[(Field::Album, "A"), (Field::Date, "2001"), (Field::Catalog, "C-1")]));
        assert_eq!(r.stem, "A [C-1]");
        let t = Template::parse("[%album%[ - %disc%]/]%track%").unwrap();
        assert_eq!(path(&t.render(&vals(&[(Field::Album, "A"), (Field::Track, "T")]))), "A/T");
        assert_eq!(path(&t.render(&vals(&[(Field::Disc, "2"), (Field::Track, "T")]))), "T");

        // A static folder, and a file name left empty.
        let t = Template::parse("some_static_folder/%artist% - %track%").unwrap();
        let r = t.render(&vals(&[(Field::Artist, "A"), (Field::Track, "B")]));
        assert_eq!(r.folders, [("some_static_folder".to_string(), false)]);
        let t = Template::parse("%album%/[%track%]").unwrap();
        assert_eq!(t.render(&vals(&[(Field::Album, "A")])).stem, "");
        let t = Template::parse("%album%/").unwrap();
        assert_eq!(t.render(&vals(&[(Field::Album, "A")])).stem, "");
        // Quotes: literal text, '' a quote.
        let t = Template::parse("'%artist%'/it''s").unwrap();
        assert_eq!(path(&t.render(&Values::default())), "%artist%/it's");
    }

    #[test]
    fn slashes_and_windows_characters() {
        let t = Template::parse("%artist%\\%album%/%tracknum% %track%").unwrap();
        let v = vals(&[
            (Field::Artist, "AC/DC"),
            (Field::Album, "Back\\Slash: \"Q\"?"),
            (Field::TrackNum, "01"),
            (Field::Track, "a<b>c|d*e"),
        ]);
        let r = t.render(&v);
        assert_eq!(path(&r), "AC／DC/Back＼Slash： ＂Q＂？/01 a＜b＞c｜d＊e");
        // Reserved names, trailing dots and spaces, control characters.
        let t = Template::parse("%album%/%track%").unwrap();
        let r = t.render(&vals(&[(Field::Album, "CON"), (Field::Track, "nul.  ")]));
        assert_eq!(path(&r), "CON_/nul_");
        let r = t.render(&vals(&[(Field::Album, "..."), (Field::Track, "x\u{1}y.")]));
        assert_eq!(path(&r), "xy");
        // Long values: each component at most 255 bytes, the file name with room for .flac.
        let r = t.render(&vals(&[(Field::Album, &"é".repeat(200)), (Field::Track, &"b".repeat(300))]));
        assert_eq!(r.folders[0].0.len(), 254);
        assert_eq!(r.stem.len(), 250);
    }

    #[test]
    fn cjk_values() {
        let t = Template::parse("%albumartist%/[%catalog% ]%album%/%disc%-%tracknum% %track%").unwrap();
        let v = vals(&[
            (Field::AlbumArtist, "架空の楽団"),
            (Field::Album, "夜明けの歌／第二集"),
            (Field::Catalog, "XX-0001"),
            (Field::Disc, "1"),
            (Field::TrackNum, "07"),
            (Field::Track, "ｶﾀｶﾅ？"),
        ]);
        let r = t.render(&v);
        assert_eq!(path(&r), "架空の楽団/XX-0001 夜明けの歌／第二集/1-07 ｶﾀｶﾅ？");
        // NFC: a decomposed value is composed.
        let r = t.render(&vals(&[(Field::Album, "e\u{301}"), (Field::Track, "x")]));
        assert_eq!(r.folders[0].0, "\u{e9}");
    }

    #[test]
    fn values_from_tags_and_record() {
        let track = Track {
            n: 4,
            pcm_id: szn_model::PcmId([1; 32]),
            rate: 44100,
            bits: 16,
            channels: 2,
            frames: 588,
            title: Some("Record Title".into()),
            artist: None,
            path: None,
            orig: None,
            crc32: None,
            crc32_skip_zero: None,
            ar1: None,
            ar2: None,
        };
        let rel = Release {
            kind: szn_model::ReleaseKind::Digital,
            folder: String::new(),
            container: None,
            title: "Record Album".into(),
            artist: "Record Artist".into(),
            title_latin: None,
            artist_latin: None,
            catalog: None,
            event: None,
            label: Some("Record Label".into()),
            date: Some("2019-05-04".into()),
            ids: None,
            claimed_ripper: None,
            comment: None,
            digital: None,
            discs: vec![szn_model::Disc { n: 1, cd: None, tracks: vec![track] }],
            files: Vec::new(),
            supersedes: None,
        };
        let t = &rel.discs[0].tracks[0];
        let comments: Vec<Vec<u8>> = vec![
            b"TITLE=Song".to_vec(),
            b"ARTIST=One".to_vec(),
            b"artist=Two".to_vec(),
            b"TRACKNUMBER=3/12".to_vec(),
            b"ALBUM=\x82\xa0".to_vec(),
            b"CATALOGNUMBER= ".to_vec(),
            b"DISCNUMBER=01".to_vec(),
        ];
        let v = track_values(&rel, 1, t, &comments, false);
        assert_eq!(v.get(Field::Track), "Song");
        assert_eq!(v.get(Field::Artist), "One, Two");
        assert_eq!(v.get(Field::TrackNum), "03");
        assert_eq!(v.get(Field::Album), "あ");
        assert_eq!(v.get(Field::Disc), "1");
        assert_eq!(v.get(Field::Label), "Record Label");
        assert_eq!(v.get(Field::Catalog), "");
        assert_eq!((v.get(Field::Date), v.get(Field::Year)), ("2019-05-04", "2019"));
        assert_eq!(v.get(Field::AlbumArtist), rel.artist);
        // An image's comments: title and number from the record.
        let v = track_values(&rel, 1, t, &comments, true);
        assert_eq!((v.get(Field::Track), v.get(Field::TrackNum)), ("Record Title", "04"));
        // No comments: the record.
        let v = track_values(&rel, 1, t, &[], false);
        assert_eq!(
            (v.get(Field::Album), v.get(Field::Disc), v.get(Field::Artist)),
            ("Record Album", "", "Record Artist")
        );
        assert_eq!(number("A1", 2), "A1");
        assert_eq!(number("7", 2), "07");
        assert_eq!(number("123", 2), "123");
        assert_eq!(year("c. 1998"), "1998");
    }

    #[test]
    fn skip_patterns() {
        assert!(skip_matches("Scans/*", "Scans/Front.jpg"));
        assert!(skip_matches("scans/*", "Scans/Sub/Back.jpg"));
        assert!(skip_matches("Scans", "Scans/Front.jpg"));
        assert!(skip_matches("Scans/", "Scans/Front.jpg"));
        assert!(!skip_matches("Scans/*", "Cover.jpg"));
        assert!(skip_matches("Cover.jpg", "cover.JPG"));
        assert!(skip_matches("*.m3u", "Disc 1/list.m3u"));
        assert!(!skip_matches("*.m3u", "list.m3u8"));
        assert!(skip_matches("**/*.png", "a/b/c.png"));
        assert!(!skip_matches("a/*.png", "a/b/c.png"));
        assert!(skip_matches("?.log", "x.log"));
        assert!(!skip_matches("?.log", "xy.log"));
    }
}
