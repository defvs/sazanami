//! Checks of the app's QML sources, for the rules that keep data from other peers inert: every text element shows
//! plain text, nothing opens or loads a URL, and pictures come only from the app's own resources (covers and other
//! pictures from the node go through `Picture`, decoded in Rust).

use std::path::{Path, PathBuf};

/// Controls whose default content shows their text in a text element of Qt's own (in `Text.AutoText`): each use must
/// replace `contentItem`.
const TEXT_CONTROLS: &[&str] = &[
    "Button",
    "CheckBox",
    "CheckDelegate",
    "ComboBox",
    "DelayButton",
    "ItemDelegate",
    "MenuBarItem",
    "MenuItem",
    "RadioButton",
    "RadioDelegate",
    "RoundButton",
    "SwipeDelegate",
    "Switch",
    "SwitchDelegate",
    "TabButton",
    "ToolButton",
];

/// Elements allowed only in the one file that wraps them.
const WRAPPED: &[(&str, &str)] =
    &[("Text", "PText.qml"), ("TextField", "Field.qml"), ("TextArea", "Area.qml"), ("Dialog", "Dlg.qml")];

/// Never used: elements and calls that show rich text, open URLs, load remote content or run code from strings.
const BANNED: &[&str] = &[
    "Label",
    "ToolTip",
    "Text.RichText",
    "Text.StyledText",
    "Text.MarkdownText",
    "Text.AutoText",
    "TextEdit.RichText",
    "TextEdit.MarkdownText",
    "TextEdit.AutoText",
    "onLinkActivated",
    "openUrlExternally",
    "XMLHttpRequest",
    "createQmlObject",
    "Qt.include",
    "loadHtml",
    "WebView",
    "WebEngineView",
    "QtWebEngine",
    "QtWebView",
    "AnimatedImage",
    "BorderImage",
    "AnimatedSprite",
    "MediaPlayer",
    "FontLoader",
];

fn qml_files() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("qml");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("qml folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "qml"))
        .collect();
    v.sort();
    assert!(v.len() > 10, "QML files not found in {}", dir.display());
    v
}

/// The source without comments and with string contents blanked (their quotes kept), so that words in comments and
/// strings are not taken for code. Positions are kept.
fn code_only(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                out.push(if b[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            out.push_str("  ");
            i += 2;
        } else if c == '"' || c == '\'' || c == '`' {
            out.push(c);
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == '\\' {
                    out.push(' ');
                    i += 1;
                }
                if i < b.len() {
                    out.push(if b[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            if i < b.len() {
                out.push(c);
                i += 1;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `word` appears as a whole word (not part of a longer name, not after a dot unless it holds one).
fn find_word(code: &str, word: &str) -> Vec<usize> {
    find(code, word, false)
}

/// Where `word` appears as a whole word, after a dot too (`Qt.openUrlExternally`).
fn find_any(code: &str, word: &str) -> Vec<usize> {
    find(code, word, true)
}

fn find(code: &str, word: &str, after_dot: bool) -> Vec<usize> {
    let mut found = Vec::new();
    let mut start = 0;
    while let Some(off) = code[start..].find(word) {
        let at = start + off;
        let end = at + word.len();
        let before = code[..at].chars().next_back();
        let after = code[end..].chars().next();
        let dotted = word.contains('.');
        let ok_before = before.is_none_or(|c| !is_ident(c) && (dotted || after_dot || c != '.'));
        let ok_after = after.is_none_or(|c| !is_ident(c));
        if ok_before && ok_after {
            found.push(at);
        }
        start = at + word.len().max(1);
    }
    found
}

/// Element declarations `Name {`: the name's position and the block's text at its own depth (nested blocks blanked).
fn elements(code: &str, name: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for at in find_word(code, name) {
        let rest = &code[at + name.len()..];
        let trimmed = rest.trim_start();
        if !trimmed.starts_with('{') {
            continue;
        }
        let open = at + name.len() + (rest.len() - trimmed.len());
        let mut depth = 0;
        let mut own = String::new();
        for c in code[open..].chars() {
            match c {
                '{' => {
                    depth += 1;
                    if depth == 1 {
                        continue;
                    }
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            if depth == 1 {
                own.push(c);
            }
        }
        out.push((at, own));
    }
    out
}

fn line_of(code: &str, at: usize) -> usize {
    code[..at].matches('\n').count() + 1
}

fn check(name: &str, src: &str) -> Vec<String> {
    let code = code_only(src);
    let mut bad = Vec::new();
    for word in BANNED {
        for at in find_any(&code, word) {
            bad.push(format!("{name}:{}: {word} is not allowed", line_of(&code, at)));
        }
    }
    for (el, home) in WRAPPED {
        if name != *home {
            for (at, _) in elements(&code, el) {
                bad.push(format!("{name}:{}: use the app's wrapper ({home}) instead of {el}", line_of(&code, at)));
            }
        }
    }
    for el in TEXT_CONTROLS {
        for (at, own) in elements(&code, el) {
            if find_word(&own, "contentItem").is_empty() {
                bad.push(format!("{name}:{}: {el} must replace its contentItem with plain text", line_of(&code, at)));
            }
        }
    }
    for el in ["Text", "TextEdit", "TextArea"] {
        for (at, own) in elements(&code, el) {
            if !own.contains("textFormat") {
                bad.push(format!("{name}:{}: {el} without textFormat", line_of(&code, at)));
            }
        }
    }
    // Every textFormat set is plain text.
    for at in find_word(&code, "textFormat") {
        let rest = code[at + "textFormat".len()..].trim_start();
        if let Some(v) = rest.strip_prefix(':') {
            let v = v.trim_start();
            if !(v.starts_with("Text.PlainText") || v.starts_with("TextEdit.PlainText")) {
                bad.push(format!("{name}:{}: textFormat other than plain text", line_of(&code, at)));
            }
        }
    }
    for (at, own) in elements(&code, "Dialog") {
        if !find_word(&own, "title").is_empty() || find_word(&own, "header").is_empty() {
            bad.push(format!("{name}:{}: Dialog must set its own header, not title", line_of(&code, at)));
        }
    }
    // Pictures in Qt's own Image only from the app's resources.
    for (at, own) in elements(&code, "Image") {
        let src_at = find_word(&own, "source");
        let ok = src_at.len() == 1
            && own[src_at[0] + "source".len()..].trim_start().starts_with(':')
            && literal_after(src, &code, at, "source").is_some_and(|s| s.starts_with("qrc:/sazanami/"));
        if !ok {
            bad.push(format!("{name}:{}: Image only with a qrc:/sazanami/ source", line_of(&code, at)));
        }
    }
    // Pages are loaded from the app's own files only, by the shell.
    for word in ["setSource", "resolvedUrl"] {
        if name != "Shell.qml" {
            for at in find_any(&code, word) {
                bad.push(format!("{name}:{}: {word} only in Shell.qml", line_of(&code, at)));
            }
        }
    }
    for (at, own) in elements(&code, "Loader") {
        for s in find_word(&own, "source") {
            let rest = own[s + "source".len()..].trim_start();
            if let Some(after) = rest.strip_prefix(':') {
                let v: String = after.lines().next().unwrap_or("").trim().to_owned();
                // A literal file name, or a choice between literals.
                let choices: Vec<&str> = match v.split_once('?') {
                    Some((_, branches)) => branches.split(':').collect(),
                    None => vec![v.as_str()],
                };
                let only_literals = choices.iter().all(|p| {
                    let p = p.trim().trim_end_matches(';').trim();
                    p.len() >= 2 && p.starts_with('"') && p.ends_with('"')
                });
                let lit = literal_after(src, &code, at, "source");
                if !only_literals || lit.as_deref().is_some_and(|l| !(l.is_empty() || l.ends_with(".qml"))) {
                    bad.push(format!(
                        "{name}:{}: Loader source must be one of the app's QML files",
                        line_of(&code, at)
                    ));
                }
            }
        }
    }
    bad
}

/// The first string literal after `prop:` inside the element at `at` (from the original source).
fn literal_after(src: &str, code: &str, at: usize, prop: &str) -> Option<String> {
    let block = &code[at..];
    let p = find_word(block, prop).into_iter().next()?;
    let from = at + p + prop.len();
    let rest = &src[from..];
    let q = rest.find('"')?;
    let line_end = rest.find('\n').unwrap_or(rest.len());
    if q > line_end {
        return None;
    }
    let s = &rest[q + 1..];
    let e = s.find('"')?;
    Some(s[..e].to_owned())
}

#[test]
fn qml_shows_peer_data_as_plain_text() {
    let mut bad = Vec::new();
    for f in qml_files() {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let src = std::fs::read_to_string(&f).expect("read QML");
        bad.extend(check(&name, &src));
    }
    assert!(bad.is_empty(), "QML rules broken:\n{}", bad.join("\n"));
}

#[test]
fn the_check_catches_what_it_should() {
    let cases = [
        ("Text { text: modelData.title }", "use the app's wrapper"),
        ("Label { text: x }", "Label is not allowed"),
        ("Button { text: name }", "must replace its contentItem"),
        ("CheckBox { text: name }", "must replace its contentItem"),
        ("ComboBox { model: names }", "must replace its contentItem"),
        ("PText { textFormat: Text.RichText }", "is not allowed"),
        ("PText { textFormat: someFormat }", "textFormat other than plain text"),
        ("Item { onClicked: Qt.openUrlExternally(note.text) }", "openUrlExternally is not allowed"),
        ("Image { source: \"https://example.com/x.png\" }", "Image only with a qrc:/sazanami/ source"),
        ("Image { source: cover.url }", "Image only with a qrc:/sazanami/ source"),
        ("ToolTip.text: peer.name", "ToolTip is not allowed"),
        ("Loader { source: page.file }", "Loader source must be one of the app's QML files"),
        ("Item { Component.onCompleted: loader.setSource(x) }", "setSource only in Shell.qml"),
        ("Dialog { title: peer.name }", "use the app's wrapper"),
        ("TextEdit { text: log }", "TextEdit without textFormat"),
    ];
    for (src, want) in cases {
        let found = check("Case.qml", src);
        assert!(found.iter().any(|m| m.contains(want)), "{src:?}: wanted {want:?}, got {found:?}");
    }
    let fine = [
        "PText { text: \"<b>Text {</b>\" } // Label { }",
        "Btn { text: modelData.title }",
        "Button { text: x; contentItem: PText { text: parent.text } }",
        "Image { source: \"qrc:/sazanami/icon.png\" }",
        "Loader { source: active ? \"Driver.qml\" : \"\" }",
    ];
    for src in fine {
        let found = check("Case.qml", src);
        assert!(found.is_empty(), "{src:?}: {found:?}");
    }
}
