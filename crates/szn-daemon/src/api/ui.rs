//! The web UI (SPEC §10, Local API): static files built into the binary, served at `/` and `/ui/…`, and the headers
//! every answer carries. Everything the page shows that came from peers is put in the page as text by `app.js`; the
//! Content-Security-Policy allows no inline script or style and nothing from elsewhere.

use axum::extract::{Path, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// The page.
const INDEX: &str = include_str!("../../ui/index.html");
/// The script.
const APP_JS: &str = include_str!("../../ui/app.js");
/// The style sheet.
const STYLE_CSS: &str = include_str!("../../ui/style.css");
/// The icon (PNG).
const ICON_PNG: &[u8] = include_bytes!("../../ui/icon.png");

/// The Content-Security-Policy of every answer: only this origin's script, style, images and fetches; no inline script
/// or style, no `eval`, no plugins, no framing, no `<base>`, forms only to this origin.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; \
                       connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
                       frame-ancestors 'none'";

/// A page that says how to log in (no session), or why a login link failed.
fn gate(status: StatusCode, lines: &[&str]) -> Response {
    let mut body = String::from(
        "<!doctype html><html lang=en><meta charset=utf-8>\
         <meta name=viewport content=\"width=device-width,initial-scale=1\"><meta name=color-scheme content=\"light dark\">\
         <title>Sazanami</title><link rel=stylesheet href=/ui/style.css><link rel=icon href=/ui/icon.png>\
         <main class=gate><h1>Sazanami</h1>",
    );
    for l in lines {
        body.push_str("<p>");
        body.push_str(l);
        body.push_str("</p>");
    }
    body.push_str("</main></html>");
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

/// `/` without a session.
pub fn login_needed() -> Response {
    gate(StatusCode::UNAUTHORIZED, &["Run <code>szn ui</code> for a login link."])
}

/// `/login` with a code that was used or has expired.
pub fn login_failed() -> Response {
    gate(
        StatusCode::FORBIDDEN,
        &["This login link was used already or has expired.", "Run <code>szn ui</code> for a new one."],
    )
}

/// `/`: the page.
pub async fn index() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], INDEX).into_response()
}

/// `/ui/{file}`: the script, style sheet and icon.
pub async fn asset(Path(file): Path<String>) -> Response {
    let (mime, body): (&str, &[u8]) = match file.as_str() {
        "app.js" => ("text/javascript; charset=utf-8", APP_JS.as_bytes()),
        "style.css" => ("text/css; charset=utf-8", STYLE_CSS.as_bytes()),
        "icon.png" => ("image/png", ICON_PNG),
        _ => return (StatusCode::NOT_FOUND, "no such file").into_response(),
    };
    ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

/// The MIME type of an image the page may show: JPEG or PNG by their magic bytes; nothing else (never SVG).
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else {
        None
    }
}

/// Headers on every answer: the Content-Security-Policy, `nosniff`, no referrer, no framing, same-origin only; and
/// `no-store` unless the route set its own caching.
pub async fn headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert("cross-origin-opener-policy", HeaderValue::from_static("same-origin"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_by_magic_bytes() {
        assert_eq!(image_type(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\n\0\0"), Some("image/png"));
        assert_eq!(image_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"), None);
        assert_eq!(image_type(b"<html><script>alert(1)</script>"), None);
        assert_eq!(image_type(b"GIF89a"), None);
        assert_eq!(image_type(b"\x89PNG"), None);
        assert_eq!(image_type(b""), None);
    }

    /// The script never puts text into the page as HTML, and never runs text as code.
    #[test]
    fn script_builds_text_nodes_only() {
        for bad in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function",
            "setTimeout(\"",
            "setInterval(\"",
            "createContextualFragment",
            "srcdoc",
            "javascript:",
            ".href =",
        ] {
            assert!(!APP_JS.contains(bad), "app.js uses {bad}");
        }
        assert!(!INDEX.contains("<script>") && !INDEX.contains("style="), "no inline script or style");
        assert!(!STYLE_CSS.contains("url(") && !STYLE_CSS.contains("@import"), "the style sheet loads nothing");
    }
}
