//! Text from the API shown on a terminal: peers write titles, names, notes, paths and logs, and a control or
//! direction character in them could make the terminal do or show something else (move the cursor, rewrite a line,
//! set the window title, reverse text). Such characters are removed when the output goes to a terminal; `--json` and
//! output to a pipe or a file are left as the API answered.

use std::io::IsTerminal;

use serde_json::{Map, Value};

/// Whether standard output is a terminal.
pub fn stdout() -> bool {
    std::io::stdout().is_terminal()
}

/// Whether standard error is a terminal.
pub fn stderr() -> bool {
    std::io::stderr().is_terminal()
}

/// A character that must not reach a terminal from peer text: C0 controls, DEL, C1 controls, and the Unicode
/// direction marks, embeddings, overrides and isolates.
fn unsafe_char(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Text shown on one line: tabs and line breaks become spaces, the other unsafe characters go.
pub fn line(s: &str) -> String {
    s.chars()
        .filter_map(|c| if matches!(c, '\t' | '\n' | '\r') { Some(' ') } else { (!unsafe_char(c)).then_some(c) })
        .collect()
}

/// Text shown on several lines on purpose (a log, a note): line breaks and tabs stay, the other unsafe characters
/// (a carriage return included) go.
pub fn text(s: &str) -> String {
    s.chars().filter(|&c| matches!(c, '\t' | '\n') || !unsafe_char(c)).collect()
}

/// An API answer with every string and object key cleaned: [`text`] under the keys `text` and `about`, [`line`]
/// elsewhere. The lines of an import's `texts` stay as they are (findings mark them by byte offsets); they are
/// cleaned as they are printed.
pub fn value(v: &Value) -> Value {
    walk(v, false)
}

fn walk(v: &Value, multi: bool) -> Value {
    match v {
        Value::String(s) if multi => Value::String(text(s)),
        Value::String(s) => Value::String(line(s)),
        Value::Array(a) => Value::Array(a.iter().map(|x| walk(x, multi)).collect()),
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, x) in o {
                let x = match k.as_str() {
                    "texts" => match x {
                        Value::Object(files) => {
                            Value::Object(files.iter().map(|(f, lines)| (line(f), lines.clone())).collect())
                        }
                        other => walk(other, false),
                    },
                    "text" | "about" => walk(x, true),
                    _ => walk(x, false),
                };
                out.insert(line(k), x);
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// An answer to print on standard output: cleaned when it is a terminal.
pub fn out(v: &Value) -> std::borrow::Cow<'_, Value> {
    if stdout() { std::borrow::Cow::Owned(value(v)) } else { std::borrow::Cow::Borrowed(v) }
}

/// An answer to print on standard error: cleaned when it is a terminal.
pub fn err(v: &Value) -> std::borrow::Cow<'_, Value> {
    if stderr() { std::borrow::Cow::Owned(value(v)) } else { std::borrow::Cow::Borrowed(v) }
}

/// A message (an error that may quote peer text) to print on standard error: cleaned when it is a terminal.
pub fn err_text(s: &str) -> String {
    if stderr() { text(s) } else { s.to_owned() }
}

/// A message to print on standard output: cleaned when it is a terminal.
pub fn out_text(s: &str) -> String {
    if stdout() { text(s) } else { s.to_owned() }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Security review M17: control and direction characters in peer text (an escape sequence that sets the window
    /// title or clears the screen, a carriage return that rewrites a line, a right-to-left override that reverses a
    /// file name) do not reach the terminal; line breaks stay only in text shown on several lines on purpose.
    #[test]
    fn peer_text_for_a_terminal() {
        let evil = "Ti\x1b]0;owned\x07tle\x1b[2J\r\u{9b}31m\u{202e}3pm.exe\u{2066}\u{200f}\u{61c}\u{7f}\0\tend\nnext";
        assert_eq!(line(evil), "Ti]0;ownedtle[2J 31m3pm.exe end next");
        assert_eq!(text(evil), "Ti]0;ownedtle[2J31m3pm.exe\tend\nnext");
        assert_eq!(line("Café — 東京 \u{200e}ok"), "Café — 東京 ok", "letters stay, a direction mark goes");
        let v = json!({
            "title": "a\x1bb",
            "notes": [{ "text": "one\ntwo\x1b[1m", "fields": { "k\x1b": "v\u{202e}" } }],
            "about": "line 1\nline 2\r",
            "texts": { "rip\x1b.log": ["raw\x1b[31m line"] },
            "n": 3,
        });
        assert_eq!(
            value(&v),
            json!({
                "title": "ab",
                "notes": [{ "text": "one\ntwo[1m", "fields": { "k": "v" } }],
                "about": "line 1\nline 2",
                "texts": { "rip.log": ["raw\x1b[31m line"] },
                "n": 3,
            })
        );
    }
}
