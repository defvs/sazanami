//! Security review M1: a program that listens where `api.json` says the daemon is, after the daemon died without
//! removing it, gets nothing from the client it can use to reach a daemon, and cannot answer in the daemon's name; a
//! daemon removes a stale `api.json` at start.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use common::daemon::{Daemon, raw};
use szn_daemon::client::{Client, Unreachable};
use szn_daemon::run::{ApiFile, Options};
use szn_daemon::state::{Paths, RootSource};

/// A listener that answers every request `200 {}` and keeps the requests' bytes.
fn squatter() -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let keep = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let mut buf = Vec::new();
            let mut b = [0u8; 4096];
            // The whole request, body too: on Windows, closing with bytes unread resets the connection, and the
            // client sees the reset instead of the answer.
            let mut end = None;
            while end.is_none_or(|e| buf.len() < e) {
                if end.is_none()
                    && let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&buf[..h]).to_ascii_lowercase();
                    let len = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok());
                    end = Some(h + 4 + len.unwrap_or(0));
                    continue;
                }
                match c.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&b[..n]),
                }
            }
            keep.lock().unwrap().push(String::from_utf8_lossy(&buf).into_owned());
            let body = r#"{"identity":"szn1forged","device":"szd1forged","state":"waiting"}"#;
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (addr, seen)
}

#[test]
fn a_listener_in_the_daemons_place_gets_nothing_usable() {
    let d = Daemon::start("");
    let api = Paths::new(&d.data).api();
    let real: ApiFile = serde_json::from_slice(&std::fs::read(&api).unwrap()).unwrap();
    assert_eq!(real.instance.len(), 32);
    // `api.json` names a port another program listens on (as after the daemon died and its port was taken), with
    // the daemon's own instance: the strongest case, since the program may pass what it gets to the live daemon.
    let (addr, seen) = squatter();
    let fake = ApiFile { addr, ..real.clone() };
    std::fs::write(&api, serde_json::to_vec(&fake).unwrap()).unwrap();
    let c = Client::for_data_dir(&d.data).unwrap();
    for (path, body) in [("/api/status", None), ("/api/identities", Some(serde_json::json!({ "key": "szn1x" })))] {
        let e = c.call(path, body.as_ref()).unwrap_err();
        assert!(e.downcast_ref::<Unreachable>().is_some(), "{e:#}");
        assert!(e.to_string().contains("not this node's daemon"), "{e:#}");
    }
    assert!(c.get("/api/status").is_err());
    assert!(c.call_bytes("/api/image/00", 1 << 20).is_err());
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 4);
    for req in &seen {
        assert!(!req.contains(&d.token), "the token reached the listener");
        let auth = req
            .lines()
            .find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case("authorization")).map(|(_, v)| v))
            .expect("a proof");
        assert!(auth.starts_with("SznProof "), "{auth}");
        // What it got is no use with the daemon: not for the Host the daemon answers to, nor for the one it was
        // made for, nor again.
        let target = req.split(' ').nth(1).unwrap();
        let method = req.split(' ').next().unwrap();
        let body = (method == "POST").then_some("{}");
        let json = [("Authorization", auth), ("Content-Type", "application/json")];
        let headers = if body.is_some() { &json[..] } else { &json[..1] };
        let r = d.raw(method, target, headers, body);
        assert_eq!(r.status, 401, "{method} {target}: {}", r.body);
        assert!(!r.headers.iter().any(|(k, _)| k == "szn-answer"));
        let mut with_host = vec![("Host", addr.to_string())];
        with_host.extend(headers.iter().map(|(k, v)| (*k, v.to_string())));
        let with_host: Vec<(&str, &str)> = with_host.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(raw(d.addr, method, target, &with_host, body).status, 421, "{method} {target}");
    }
    std::fs::write(&api, serde_json::to_vec(&real).unwrap()).unwrap();
    let c = Client::for_data_dir(&d.data).unwrap();
    assert!(c.get("/api/status").unwrap()["identity"].as_str().unwrap().starts_with("szn1"));
    // A daemon from before the instance (or anything without one) is not taken for this one.
    std::fs::write(&api, serde_json::to_vec(&ApiFile { instance: String::new(), ..real.clone() }).unwrap()).unwrap();
    assert!(Client::for_data_dir(&d.data).is_err());
    std::fs::write(&api, serde_json::to_vec(&real).unwrap()).unwrap();
}

/// The client's proofs reach the live daemon and its answers carry the daemon's proof; another instance of the
/// daemon (as after a restart) does not take them.
#[test]
fn proofs_are_bound_to_the_daemon_instance() {
    let d = Daemon::start("");
    let api = Paths::new(&d.data).api();
    let real: ApiFile = serde_json::from_slice(&std::fs::read(&api).unwrap()).unwrap();
    let other = Client::new(real.addr, "00000000000000000000000000000000", &d.token);
    let e = other.get("/api/status").unwrap_err();
    assert!(e.to_string().contains("not this node's daemon"), "{e:#}");
    let wrong_token = Client::new(real.addr, &real.instance, &"0".repeat(64));
    assert!(wrong_token.get("/api/status").is_err());
    let ok = Client::new(real.addr, &real.instance, &d.token);
    assert!(ok.get("/api/status").is_ok());
    let (status, v) = ok.call("/api/no-such-route", None).unwrap();
    assert_eq!((status, v["error"].as_str()), (404, Some("no such route")), "a refusal, with the daemon's proof");
}

/// A daemon that starts removes the `api.json` an earlier one left, before it listens: even when it then fails to
/// listen, no client is sent to the old address.
#[test]
fn a_stale_api_json_is_removed_at_start() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let out = tmp.path().join("root.key");
    szn_daemon::state::init(&Paths::new(&data), RootSource::New { out, passphrase: None }, None).unwrap();
    std::fs::write(
        data.join("config.toml"),
        format!(
            "accuraterip = false\nmdns = false\nupnp = false\ndownload_dir = {}\n",
            toml::Value::String(tmp.path().join("downloads").display().to_string())
        ),
    )
    .unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = Paths::new(&data).api();
    let stale = ApiFile { addr: taken.local_addr().unwrap(), pid: 1, instance: "11".repeat(16) };
    std::fs::write(&api, serde_json::to_vec(&stale).unwrap()).unwrap();
    let opts = Options {
        data_dir: data.clone(),
        config: None,
        listen: Some(taken.local_addr().unwrap()),
        embedded: None,
        system_backup: None,
        backup_every: None,
    };
    let e = szn_daemon::run::run(opts, None).unwrap_err();
    assert!(format!("{e:#}").contains("listening for the API"), "{e:#}");
    assert!(!api.exists(), "the stale api.json is still there");
    assert!(Client::for_data_dir(&data).is_err());
}
