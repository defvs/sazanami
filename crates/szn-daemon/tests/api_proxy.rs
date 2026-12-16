//! The API client and the proxy settings of the environment. The client runs in a child process of this test (the
//! same test binary) started with the settings, so that this process's environment is never changed.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::daemon::Daemon;

/// Set in the child process.
const CHILD: &str = "SZN_TEST_PROXY_CHILD";

/// Security review M4: with `http_proxy`, `HTTPS_PROXY` or `ALL_PROXY` set (and nothing in `NO_PROXY`), the client of
/// the local API still talks to the daemon directly: no request, and nothing made with the token, reaches the proxy.
#[test]
fn the_client_ignores_proxy_settings() {
    if std::env::var_os(CHILD).is_some() {
        let d = Daemon::start("");
        let status = d.get("/api/status");
        assert!(status["identity"].as_str().is_some_and(|i| i.starts_with("szn1")), "{status}");
        return;
    }
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", proxy.local_addr().unwrap());
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    std::thread::spawn(move || {
        for c in proxy.incoming() {
            counter.fetch_add(1, Ordering::SeqCst);
            drop(c);
        }
    });
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "the_client_ignores_proxy_settings", "--test-threads=1"]).env(CHILD, "1");
    for k in ["http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"] {
        child.env(k, &url);
    }
    for k in ["no_proxy", "NO_PROXY"] {
        child.env_remove(k);
    }
    let out = child.output().unwrap();
    assert!(
        out.status.success(),
        "the client with proxy settings: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "the child ran no test");
    assert_eq!(seen.load(Ordering::SeqCst), 0, "requests sent to the proxy");
}
