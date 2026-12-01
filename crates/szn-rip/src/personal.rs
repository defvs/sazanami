//! What the import review highlights (SPEC §12): anything in a text file or tag that looks like a file path, a user
//! name, an e-mail address or a URL. Logs hold the ripper's paths (`Filename Z:\Music\...`) and cannot be edited
//! without breaking their checksum; store files carry the buyer's or the store's URLs. Findings are hints for the
//! user, so the patterns lean towards finding too much.

use szn_model::draft::{FindingKind, ReviewFinding, Severity, TextSpan};

/// One match in a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// What it looks like.
    pub kind: FindingKind,
    /// Byte range in the line.
    pub start: usize,
    /// End of the range.
    pub end: usize,
}

/// Every match in one line, in order of start (a user name inside a path comes after the path).
pub fn scan_line(line: &str) -> Vec<Match> {
    let mut out = Vec::new();
    urls(line, &mut out);
    emails(line, &mut out);
    paths(line, &mut out);
    out.sort_by_key(|m| (m.start, std::cmp::Reverse(m.end)));
    out
}

/// Findings for every line of a decoded text file (`file` is its path in the release). Lines are numbered from 1;
/// spans are byte ranges in the line.
pub fn scan_text(file: &str, text: &str) -> Vec<ReviewFinding> {
    let mut out = Vec::new();
    for (i, (_, line)) in crate::text::lines(text).into_iter().enumerate() {
        for m in scan_line(line) {
            out.push(finding(file, i as u32 + 1, line, &m, ""));
        }
    }
    out
}

/// Findings for an audio file's tags: each comment (decoded as UTF-8 with replacement) is one line, numbered from 1
/// in the file's comment order; `file` is the audio file's path in the release.
pub fn scan_comments(file: &str, comments: &[Vec<u8>]) -> Vec<ReviewFinding> {
    let mut out = Vec::new();
    for (i, c) in comments.iter().enumerate() {
        let line = String::from_utf8_lossy(c);
        for m in scan_line(&line) {
            out.push(finding(file, i as u32 + 1, &line, &m, "tag "));
        }
    }
    out
}

fn finding(file: &str, line_no: u32, line: &str, m: &Match, what: &str) -> ReviewFinding {
    let label = match m.kind {
        FindingKind::PersonalPath => "file path",
        FindingKind::PersonalUserName => "user name",
        FindingKind::PersonalEmail => "e-mail address",
        _ => "URL",
    };
    ReviewFinding {
        severity: Severity::Highlight,
        kind: m.kind,
        file: Some(file.to_owned()),
        span: Some(TextSpan { line: line_no, start: m.start as u32, end: m.end as u32 }),
        message: format!("{what}{label}: {}", &line[m.start..m.end]),
    }
}

fn word_start(line: &str, i: usize) -> bool {
    line[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric())
}

fn urls(line: &str, out: &mut Vec<Match>) {
    let lower = line.to_ascii_lowercase();
    let mut i = 0;
    while i < line.len() {
        let rest = &lower[i..];
        let scheme = ["https://", "http://", "ftp://", "www."].iter().find(|s| rest.starts_with(**s));
        if let Some(s) = scheme.filter(|_| word_start(line, i)) {
            let body = &line[i + s.len()..];
            let len = body.find(|c: char| c.is_whitespace() || "\"'<>()[]{}`".contains(c)).unwrap_or(body.len());
            let end = i + s.len() + body[..len].trim_end_matches(['.', ',', ';', ':', '!', '?']).len();
            if end > i + s.len() {
                out.push(Match { kind: FindingKind::PersonalUrl, start: i, end });
                i = end;
                continue;
            }
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn emails(line: &str, out: &mut Vec<Match>) {
    let b = line.as_bytes();
    let local = |c: u8| c.is_ascii_alphanumeric() || b"._%+-".contains(&c);
    let domain = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'-';
    for (at, _) in line.match_indices('@') {
        let start = (0..at).rev().take_while(|&j| local(b[j])).last().unwrap_or(at);
        let end = (at + 1..b.len()).take_while(|&j| domain(b[j])).last().map_or(at + 1, |j| j + 1);
        let host = line[at + 1..end].trim_end_matches(['.', '-']);
        let tld = host.rsplit_once('.').map(|(_, t)| t);
        if start < at && tld.is_some_and(|t| t.len() >= 2 && t.bytes().all(|c| c.is_ascii_alphabetic())) {
            let end = at + 1 + host.len();
            if !out.iter().any(|m| m.start <= start && end <= m.end) {
                out.push(Match { kind: FindingKind::PersonalEmail, start, end });
            }
        }
    }
}

/// Folders whose next component is a user name.
const USER_DIRS: &[&str] = &["users", "documents and settings", "home"];

fn paths(line: &str, out: &mut Vec<Match>) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let drive =
            i + 2 < b.len() && b[i].is_ascii_alphabetic() && b[i + 1] == b':' && matches!(b[i + 2], b'\\' | b'/');
        let unc = b[i..].starts_with(b"\\\\") && b.get(i + 2).is_some_and(|c| c.is_ascii_alphanumeric());
        let unix = ["/home/", "/Users/", "/mnt/", "/media/", "/Volumes/", "/run/media/", "~/"]
            .iter()
            .any(|p| b[i..].starts_with(p.as_bytes()));
        if (drive || unc || unix) && word_start(line, i) && !inside(out, i) {
            // Paths hold spaces: a path runs to a quote, a `|`, or the end of the line.
            let len = line[i..].find(['"', '|', '<', '>', '\t']).unwrap_or(line.len() - i);
            let end = i + line[i..i + len].trim_end().len();
            out.push(Match { kind: FindingKind::PersonalPath, start: i, end });
            user_name(line, i, end, out);
            i = end.max(i + 1);
            continue;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn inside(out: &[Match], i: usize) -> bool {
    out.iter().any(|m| m.start <= i && i < m.end)
}

/// The component after `Users`, `Documents and Settings` or `home` in the path `line[start..end]`.
fn user_name(line: &str, start: usize, end: usize, out: &mut Vec<Match>) {
    let path = &line[start..end];
    let mut pos = 0;
    let comps: Vec<(usize, &str)> = path
        .split(['\\', '/'])
        .map(|c| {
            let p = pos;
            pos += c.len() + 1;
            (p, c)
        })
        .collect();
    for w in comps.windows(2) {
        if USER_DIRS.iter().any(|d| w[0].1.eq_ignore_ascii_case(d)) && !w[1].1.is_empty() {
            let s = start + w[1].0;
            out.push(Match { kind: FindingKind::PersonalUserName, start: s, end: s + w[1].1.len() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(line: &str) -> Vec<(FindingKind, &str)> {
        scan_line(line).into_iter().map(|m| (m.kind, &line[m.start..m.end])).collect()
    }

    #[test]
    fn patterns() {
        use FindingKind::*;
        assert_eq!(
            kinds("     Filename Z:\\Music\\Burning Red\\01 Burning Red.wav"),
            [(PersonalPath, "Z:\\Music\\Burning Red\\01 Burning Red.wav")]
        );
        assert_eq!(
            kinds("Filename C:\\Users\\taro\\Music\\x.wav"),
            [(PersonalPath, "C:\\Users\\taro\\Music\\x.wav"), (PersonalUserName, "taro")]
        );
        assert_eq!(
            kinds("/home/alice/rips/a.flac"),
            [(PersonalPath, "/home/alice/rips/a.flac"), (PersonalUserName, "alice")]
        );
        assert_eq!(kinds("\\\\nas\\music\\a.wav"), [(PersonalPath, "\\\\nas\\music\\a.wav")]);
        assert_eq!(kinds("COMMENT=Visit https://artist.bandcamp.com."), [(PersonalUrl, "https://artist.bandcamp.com")]);
        assert_eq!(kinds("see www.example.org/x)"), [(PersonalUrl, "www.example.org/x")]);
        assert_eq!(kinds("mail me: a.b+c@mail.example.jp."), [(PersonalEmail, "a.b+c@mail.example.jp")]);
        assert_eq!(kinds("https://u@host.example.com/"), [(PersonalUrl, "https://u@host.example.com/")]);
        // Not matches: a ratio, an @ without a domain, AC/DC, a drive letter inside a word, a time.
        for s in ["AC/DC", "x@y", "a@b.c1", "ABC:\\x", "12:30", "0:02:20.00", "Read offset correction : 6"] {
            assert!(kinds(s).is_empty(), "{s}: {:?}", kinds(s));
        }
    }

    #[test]
    fn findings() {
        let f = scan_text("a.log", "x\r\n  Filename D:\\rip\\a.wav\r\n");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].span, Some(TextSpan { line: 2, start: 11, end: 23 }));
        assert_eq!(f[0].severity, Severity::Highlight);
        let f = scan_comments("01.flac", &[b"TITLE=a".to_vec(), b"COMMENT=Visit https://x.bandcamp.com".to_vec()]);
        assert_eq!((f.len(), f[0].kind, f[0].span.unwrap().line), (1, FindingKind::PersonalUrl, 2));
    }
}
