//! The engine against a node over HTTP: an in-process server answering `/api/play` as the contract says (a held
//! track at once; a previewed one as its bytes arrive, waiting and then 204 when none have; 416 past the end), behind
//! the daemon's own access checks (request and answer proofs), read through the app's connection.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::json;
use szn_daemon::api::auth::{Auth, guard};

use super::net::{Fail, Node, Range, Source};
use super::testing::{Harness, decoded, ended, id, noise_wav, same_samples};
use super::{Event, PlayState};
use crate::conn::Conn;

const TOKEN: &str = "test-token";
const INSTANCE: &str = "test-instance";

struct Track {
    data: Vec<u8>,
    /// Bytes per second, from `from` (None: held).
    arriving: Option<(f64, Instant)>,
}

struct Node1 {
    tracks: HashMap<String, Track>,
    /// How long a range request waits for bytes that have not arrived (the node: 5 s).
    wait: Duration,
    not_yet: AtomicU64,
}

impl Node1 {
    fn ready(t: &Track) -> u64 {
        let size = t.data.len() as u64;
        match t.arriving {
            None => size,
            Some((rate, from)) => {
                ((Instant::now().saturating_duration_since(from).as_secs_f64() * rate) as u64).min(size)
            }
        }
    }
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(json!({ "error": msg }))).into_response()
}

async fn state(State(n): State<Arc<Node1>>, Path(id): Path<String>) -> Response {
    let Some(t) = n.tracks.get(&id) else {
        return axum::Json(json!({"held": false, "size": 0, "ready": 0, "seconds": 0.0, "state": "none", "error": ""}))
            .into_response();
    };
    let size = t.data.len() as u64;
    let ready = Node1::ready(t);
    let state = match t.arriving {
        None => "held",
        Some(_) if ready == 0 => "waiting",
        Some(_) => "arriving",
    };
    let seconds = (size - 44) as f64 / 176_400.0;
    axum::Json(json!({"held": t.arriving.is_none(), "size": size, "ready": ready, "seconds": seconds,
        "state": state, "error": ""}))
    .into_response()
}

async fn play(State(n): State<Arc<Node1>>, Path(id): Path<String>, Query(q): Query<HashMap<String, u64>>) -> Response {
    let Some(t) = n.tracks.get(&id) else { return error(StatusCode::NOT_FOUND, "no such track") };
    let (offset, len) = (q.get("offset").copied().unwrap_or(0), q.get("len").copied().unwrap_or(1 << 20));
    if len == 0 || len > 4 << 20 {
        return error(StatusCode::BAD_REQUEST, "len must be 1 to 4 MiB");
    }
    let size = t.data.len() as u64;
    if offset >= size {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let give_up = Instant::now() + n.wait;
    loop {
        let ready = Node1::ready(t);
        if ready > offset {
            let end = (offset + len).min(ready);
            let body = t.data[offset as usize..end as usize].to_vec();
            return (StatusCode::PARTIAL_CONTENT, [(header::CONTENT_TYPE, "audio/wav")], body).into_response();
        }
        if Instant::now() >= give_up {
            n.not_yet.fetch_add(1, Ordering::Relaxed);
            return StatusCode::NO_CONTENT.into_response();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Serves the tracks on a port of its own; the node and its address.
fn serve(tracks: HashMap<String, Track>, wait: Duration) -> (Arc<Node1>, SocketAddr) {
    let node = Arc::new(Node1 { tracks, wait, not_yet: AtomicU64::new(0) });
    let auth = Arc::new(Auth::new(TOKEN.into(), INSTANCE.into(), vec![]));
    let app = Router::new()
        .route("/api/play/{id}", get(play))
        .route("/api/play/{id}/state", get(state))
        .with_state(node.clone())
        .layer(axum::middleware::from_fn_with_state(auth.clone(), guard));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async move {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            auth.set_port(l.local_addr().unwrap().port());
            tx.send(l.local_addr().unwrap()).unwrap();
            axum::serve(l, app).await.unwrap();
        });
    });
    (node, rx.recv().unwrap())
}

fn node_source(addr: SocketAddr, token: &str) -> Arc<dyn Source> {
    let conn: &'static Conn = Box::leak(Box::new(Conn::for_test(addr, INSTANCE, token)));
    Arc::new(Node(conn))
}

#[test]
fn the_node_answers_as_the_contract_says() {
    let file = noise_wav(44_100, 0.5, 1);
    let mut tracks = HashMap::new();
    tracks.insert(id('a'), Track { data: file.clone(), arriving: None });
    tracks
        .insert(id('b'), Track { data: file.clone(), arriving: Some((1.0, Instant::now() + Duration::from_secs(60))) });
    let (_, addr) = serve(tracks, Duration::from_millis(300));
    let src = node_source(addr, TOKEN);
    assert_eq!(src.range(&id('a'), 100, 50), Ok(Range::Bytes(file[100..150].to_vec())));
    assert_eq!(src.range(&id('a'), file.len() as u64, 50), Ok(Range::End));
    assert_eq!(src.range(&id('b'), 0, 50), Ok(Range::NotYet));
    let st = src.state(&id('a')).unwrap();
    assert!(st.held && st.complete() && st.size == file.len() as u64);
    assert_eq!(src.state(&id('b')).unwrap().state, "waiting");
    assert_eq!(src.range(&id('c'), 0, 50), Err(Fail::Refused(404, "no such track".into())));
    // A client with another token cannot tell the node's refusal from any other program's answer (the answer's proof
    // is made with the token): the node is as good as not there, and the app connects again, reading the token anew.
    let wrong = node_source(addr, "nope");
    assert!(
        matches!(wrong.range(&id('a'), 0, 50), Err(Fail::Unreachable(m)) if m.contains("not this node's daemon")),
        "{:?}",
        wrong.range(&id('a'), 0, 50)
    );
    // Nothing listens there.
    let gone = node_source("127.0.0.1:9".parse().unwrap(), TOKEN);
    assert!(matches!(gone.range(&id('a'), 0, 50), Err(Fail::Unreachable(_))));
}

#[test]
fn plays_from_a_node_held_and_arriving_tracks_seeking_past_what_arrived() {
    let speed = 4.0;
    let held = noise_wav(44_100, 2.0, 2);
    let slow = noise_wav(44_100, 6.0, 3);
    let mut tracks = HashMap::new();
    tracks.insert(id('a'), Track { data: held.clone(), arriving: None });
    // Arrives as fast as it plays, after 1.5 s of nothing (the node answers 204 meanwhile).
    let from = Instant::now() + Duration::from_millis(1500);
    tracks.insert(id('b'), Track { data: slow.clone(), arriving: Some((176_400.0 * speed, from)) });
    let (node, addr) = serve(tracks, Duration::from_millis(500));
    let mut h = Harness::start(node_source(addr, TOKEN), speed, None);

    // A held track, to its end, every sample as it is in the file.
    h.engine.open(&id('a'));
    h.until(5.0, ended(1));
    same_samples(&h.played(), &decoded(&held), 44_100);
    assert_eq!(h.last.state, PlayState::Stopped);

    // A track that has not begun to arrive: buffering, then playing.
    h.engine.open(&id('b'));
    h.until(2.0, |s, _| s.state == PlayState::Buffering);
    h.until(5.0, |s, _| s.state == PlayState::Playing);
    assert!(node.not_yet.load(Ordering::Relaxed) > 0, "the node never answered 204");
    assert!((h.last.duration - 6.0).abs() < 1e-9);
    // Past what has arrived: buffering at the new position, then playing from there to the end.
    let before = node.not_yet.load(Ordering::Relaxed);
    h.engine.seek(5.0);
    h.until(2.0, |s, _| s.state == PlayState::Buffering && (s.position - 5.0).abs() < 1e-6);
    h.until(5.0, |s, _| s.state == PlayState::Playing && s.position >= 5.0);
    h.until(5.0, ended(2));
    assert!(node.not_yet.load(Ordering::Relaxed) > before);
    assert!(h.events.iter().all(|e| !matches!(e, Event::Failed(_))));
}

#[test]
fn a_track_the_node_does_not_have_fails() {
    let mut tracks = HashMap::new();
    tracks.insert(id('a'), Track { data: noise_wav(44_100, 1.0, 4), arriving: None });
    let (_, addr) = serve(tracks, Duration::from_millis(100));
    let mut h = Harness::start(node_source(addr, TOKEN), 1.0, None);
    // A track the node does not know: after the grace given to new previews, the track fails.
    h.engine.open(&id('f'));
    h.until(15.0, |_, ev| ev.iter().any(|e| matches!(e, Event::Failed(_))));
    assert_eq!(h.last.state, PlayState::Stopped);
    assert!(!h.last.error.is_empty());
}
