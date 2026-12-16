//! `GET/POST /api/network` (SPEC §10, Network): a desktop node keeps every switch on; a phone serves only once its
//! app reported a network, holds downloads on a metered one until the user allows them, and follows `wifi_only`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::daemon::Daemon;
use serde_json::json;

#[test]
fn desktop_keeps_everything_on() {
    let d = Daemon::start_net("");
    let v = d.get("/api/network");
    assert_eq!(v["profile"], "desktop");
    assert_eq!(
        [&v["serving"], &v["downloads_held"], &v["lan"], &v["reported"]],
        [&json!(true), &json!(false), &json!(true), &json!(false)]
    );
    assert_eq!(v["sync_interval_secs"], 5);
    assert_eq!(d.get("/api/status")["net"]["network"]["serving"], true);
    d.stop();
}

#[test]
fn phone_follows_its_network() {
    let d = Daemon::start_net("net_profile = \"phone\"\nmetered_sync_interval_secs = 600\n");
    let s = d.get("/api/settings");
    assert_eq!(
        (s["settings"]["net_profile"].clone(), s["settings"]["wifi_only"].clone()),
        (json!("phone"), json!(true))
    );
    assert!(s["restart"].as_array().unwrap().contains(&json!("net_profile")));
    let v = d.get("/api/network");
    assert_eq!([&v["serving"], &v["downloads_held"], &v["lan"]], [&json!(false), &json!(false), &json!(true)], "{v}");

    let v = d.post("/api/network", json!({ "kind": "wifi", "metered": false, "network": "100" }));
    assert_eq!([&v["serving"], &v["downloads_held"], &v["lan"]], [&json!(true), &json!(false), &json!(true)], "{v}");
    assert_eq!((v["network_changes"].clone(), v["sync_interval_secs"].clone()), (json!(0), json!(5)));

    let v = d.post("/api/network", json!({ "kind": "cellular", "metered": true, "network": "101" }));
    assert_eq!([&v["serving"], &v["downloads_held"], &v["lan"]], [&json!(false), &json!(true), &json!(false)], "{v}");
    assert_eq!((v["network_changes"].clone(), v["sync_interval_secs"].clone()), (json!(1), json!(600)));

    let v = d.post("/api/network", json!({ "metered_downloads": true }));
    assert_eq!([&v["serving"], &v["downloads_held"]], [&json!(false), &json!(false)], "{v}");

    let s = d.post("/api/settings", json!({ "wifi_only": false }));
    assert_eq!(s["pending"], json!([]), "applied at once");
    assert_eq!(d.get("/api/network")["serving"], true);
    assert_eq!(d.post("/api/network", json!({ "data_saver": true }))["serving"], false);

    assert!(d.post_refused("/api/network", json!({ "kind": "satellite" }), 400).contains("kind"));
    assert_eq!(d.get("/api/network")["kind"], "cellular", "a refused report changes nothing");
    let auth = d.bearer();
    let h = [("Authorization", auth.as_str()), ("Content-Type", "application/json")];
    assert_eq!(d.raw("POST", "/api/network", &h, Some(r#"{"colour":"blue"}"#)).status, 400, "unknown fields refused");
    assert!(d.post_refused("/api/settings", json!({ "net_profile": "tablet" }), 400).contains("net_profile"));
    d.stop();
}
