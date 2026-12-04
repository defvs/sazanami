//! `TransferModel`: the Downloads tab's one list of downloads (`GET /api/downloads`) and uploads (`GET /api/uploads`),
//! shown by state (`filter`) and sorted (`sortKey`, `sortDesc`) here, with the count of each state. `refresh()` asks
//! the node again and changes the rows in place by key (inserted, removed, moved or changed one by one), so that the
//! table keeps its scroll position and its selection while the rates move.
//!
//! In QML each row is one role, `row`: an object with the fields the table shows (`key`, `dir`, `name`, `size`,
//! `frac`, `state`, `down`, `up`, `sent`, `peers`, `eta`, `added`, `release`) and the node's own row as `job` (a
//! download) or `upload`.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;
        include!("cxx-qt-lib/qhash.h");
        type QHash_i32_QByteArray = cxx_qt_lib::QHash<cxx_qt_lib::QHashPair_i32_QByteArray>;
        include!("cxx-qt-lib/qlist.h");
        type QList_i32 = cxx_qt_lib::QList<i32>;
    }

    // A plain C++ type here, not a `#[qobject]` one: each bridge that declares the base as a QObject defines the same
    // casting symbols, and model.rs already does.
    unsafe extern "C++" {
        include!(<QtCore/QAbstractListModel>);
        type QAbstractListModel;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        // The rows shown: `all`, `downloading` (running and rebuilding), `paused`, `done`, `failed`, `cancelled`,
        // `uploading` (every upload, idle ones too).
        #[qproperty(QString, filter)]
        // The column sorted by (`name`, `size`, `progress`, `state`, `down`, `up`, `sent`, `peers`, `eta`, `added`)
        // and its direction.
        #[qproperty(QString, sort_key, cxx_name = "sortKey")]
        #[qproperty(bool, sort_desc, cxx_name = "sortDesc")]
        // Rows shown.
        #[qproperty(i32, count)]
        // Rows of each filter, JSON text of an object: {all, downloading, paused, done, failed, cancelled,
        // uploading}.
        #[qproperty(QString, counts)]
        // Finished downloads (done, failed, cancelled), shown or not.
        #[qproperty(i32, finished)]
        // A request is running.
        #[qproperty(bool, loading)]
        // The first answer came.
        #[qproperty(bool, ready)]
        // The last request's error ("" when it went well) and its HTTP status (0: the node did not answer).
        #[qproperty(QString, error)]
        #[qproperty(i32, status)]
        type TransferModel = super::TransferModelRust;

        /// Asks the node again and changes the rows in place.
        #[qinvokable]
        fn refresh(self: Pin<&mut TransferModel>);

        /// The row at `index` (undefined past the end).
        #[qinvokable]
        fn get(self: &TransferModel, index: i32) -> QVariant;

        /// The key of the row at `index` ("" past the end).
        #[qinvokable]
        #[cxx_name = "keyAt"]
        fn key_at(self: &TransferModel, index: i32) -> QString;

        /// The index of the shown row with this key (-1 when it is not shown).
        #[qinvokable]
        #[cxx_name = "indexOf"]
        fn index_of(self: &TransferModel, key: &QString) -> i32;

        /// The row with this key, shown or not (undefined when the node has none).
        #[qinvokable]
        fn find(self: &TransferModel, key: &QString) -> QVariant;

        /// The key of the download job with this number ("" when there is none).
        #[qinvokable]
        #[cxx_name = "jobKey"]
        fn job_key(self: &TransferModel, id: &QString) -> QString;

        /// Every row is here at once: nothing more to load (the table calls it near its end).
        #[qinvokable]
        #[cxx_name = "fetchNext"]
        fn fetch_next(self: Pin<&mut TransferModel>);

        /// A request failed: its message and HTTP status.
        #[qsignal]
        fn failed(self: Pin<&mut TransferModel>, message: QString, status: i32);

        /// An answer was applied (rows may have moved).
        #[qsignal]
        fn loaded(self: Pin<&mut TransferModel>);
    }

    unsafe extern "RustQt" {
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &TransferModel, parent: &QModelIndex) -> i32;

        #[cxx_override]
        fn data(self: &TransferModel, index: &QModelIndex, role: i32) -> QVariant;

        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &TransferModel) -> QHash_i32_QByteArray;
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(self: Pin<&mut TransferModel>, parent: &QModelIndex, first: i32, last: i32);
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut TransferModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(self: Pin<&mut TransferModel>, parent: &QModelIndex, first: i32, last: i32);
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut TransferModel>);
        #[inherit]
        #[cxx_name = "beginMoveRows"]
        unsafe fn begin_move_rows(
            self: Pin<&mut TransferModel>,
            source_parent: &QModelIndex,
            source_first: i32,
            source_last: i32,
            destination_parent: &QModelIndex,
            destination_child: i32,
        ) -> bool;
        #[inherit]
        #[cxx_name = "endMoveRows"]
        unsafe fn end_move_rows(self: Pin<&mut TransferModel>);
        #[inherit]
        fn index(self: &TransferModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
    }

    unsafe extern "RustQt" {
        #[qsignal]
        #[inherit]
        #[cxx_name = "dataChanged"]
        fn data_changed(
            self: Pin<&mut TransferModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for TransferModel {}
    impl cxx_qt::Initialize for TransferModel {}
}

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QByteArray, QHash, QHashPair_i32_QByteArray, QList, QModelIndex, QString, QVariant};
use serde_json::{Value, json};

use crate::model::to_variant;
use crate::rows::{ListHost, ROW_ROLE, Row, apply};

/// The filters, in the order of the Downloads tab's list.
pub const FILTERS: [&str; 7] = ["all", "downloading", "paused", "done", "failed", "cancelled", "uploading"];

/// The Rust side of `TransferModel`.
pub struct TransferModelRust {
    filter: QString,
    sort_key: QString,
    sort_desc: bool,
    count: i32,
    counts: QString,
    finished: i32,
    loading: bool,
    ready: bool,
    error: QString,
    status: i32,
    /// Every row the node gave, downloads then uploads.
    all: Vec<Row>,
    /// The rows shown, filtered and sorted.
    rows: Vec<Row>,
    /// A refresh was asked while a request ran.
    refresh_again: bool,
}

impl Default for TransferModelRust {
    fn default() -> Self {
        Self {
            filter: QString::from("all"),
            sort_key: QString::from("added"),
            sort_desc: true,
            count: 0,
            counts: QString::from(&counts_of(&[]).to_string()),
            finished: 0,
            loading: false,
            ready: false,
            error: QString::default(),
            status: 0,
            all: Vec::new(),
            rows: Vec::new(),
            refresh_again: false,
        }
    }
}

impl qobject::TransferModel {
    fn row_count(&self, parent: &QModelIndex) -> i32 {
        if parent.is_valid() { 0 } else { self.rust().rows.len() as i32 }
    }

    fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        if role != ROW_ROLE && role != 0 {
            return QVariant::default();
        }
        match usize::try_from(index.row()).ok().and_then(|i| self.rust().rows.get(i)) {
            Some(r) => to_variant(&r.value),
            None => QVariant::default(),
        }
    }

    fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        let mut h = QHash::<QHashPair_i32_QByteArray>::default();
        h.insert(ROW_ROLE, QByteArray::from("row"));
        h
    }

    fn get(&self, index: i32) -> QVariant {
        match usize::try_from(index).ok().and_then(|i| self.rust().rows.get(i)) {
            Some(r) => to_variant(&r.value),
            None => QVariant::default(),
        }
    }

    fn key_at(&self, index: i32) -> QString {
        match usize::try_from(index).ok().and_then(|i| self.rust().rows.get(i)) {
            Some(r) => QString::from(&r.key),
            None => QString::default(),
        }
    }

    fn index_of(&self, key: &QString) -> i32 {
        let k = key.to_string();
        self.rust().rows.iter().position(|r| r.key == k).map_or(-1, |i| i as i32)
    }

    fn find(&self, key: &QString) -> QVariant {
        let k = key.to_string();
        match self.rust().all.iter().find(|r| r.key == k) {
            Some(r) => to_variant(&r.value),
            None => QVariant::default(),
        }
    }

    fn job_key(&self, id: &QString) -> QString {
        let k = format!("d:{}", id.to_string().trim());
        if self.rust().all.iter().any(|r| r.key == k) { QString::from(&k) } else { QString::default() }
    }

    fn fetch_next(self: Pin<&mut Self>) {}

    fn refresh(mut self: Pin<&mut Self>) {
        if self.rust().loading {
            self.as_mut().rust_mut().refresh_again = true;
            return;
        }
        self.as_mut().set_loading(true);
        let thread = self.qt_thread();
        crate::pool::run(move || {
            let got = fetch();
            let _ = thread.queue(move |mut m| {
                m.as_mut().set_loading(false);
                match got {
                    Ok(all) => {
                        m.as_mut().set_error(QString::default());
                        m.as_mut().set_status(200);
                        m.as_mut().rust_mut().all = all;
                        m.as_mut().show();
                        m.as_mut().set_ready(true);
                        m.as_mut().loaded();
                    }
                    Err((message, status)) => {
                        m.as_mut().set_error(QString::from(&message));
                        m.as_mut().set_status(status);
                        m.as_mut().set_ready(true);
                        m.as_mut().failed(QString::from(&message), status);
                    }
                }
                if m.rust().refresh_again {
                    m.as_mut().rust_mut().refresh_again = false;
                    m.refresh();
                }
            });
        });
    }

    /// Shows the rows of the filter in the order asked, and the counts.
    fn show(mut self: Pin<&mut Self>) {
        let filter = self.rust().filter.to_string();
        let key = self.rust().sort_key.to_string();
        let desc = self.rust().sort_desc;
        let shown = view(&self.rust().all, &filter, &key, desc);
        apply(self.as_mut(), shown);
        let counts = counts_of(&self.rust().all);
        let finished = ["done", "failed", "cancelled"].iter().map(|f| counts[f].as_i64().unwrap_or(0)).sum::<i64>();
        self.as_mut().set_counts(QString::from(&counts.to_string()));
        self.as_mut().set_finished(finished as i32);
        let n = self.rust().rows.len() as i32;
        if *self.count() != n {
            self.as_mut().set_count(n);
        }
    }
}

impl ListHost for qobject::TransferModel {
    fn held(&self) -> &[Row] {
        &self.rust().rows
    }

    fn insert(mut self: Pin<&mut Self>, at: usize, rows: Vec<Row>) {
        let root = QModelIndex::default();
        let n = rows.len();
        // SAFETY: the insertion is ended right below; the rows are added between the two calls.
        unsafe { self.as_mut().begin_insert_rows(&root, at as i32, (at + n - 1) as i32) };
        {
            let mut r = self.as_mut().rust_mut();
            let tail = r.rows.split_off(at);
            r.rows.extend(rows);
            r.rows.extend(tail);
        }
        // SAFETY: ends the insertion begun above.
        unsafe { self.as_mut().end_insert_rows() };
    }

    fn remove(mut self: Pin<&mut Self>, first: usize, last: usize) {
        let root = QModelIndex::default();
        // SAFETY: the removal is ended right below; the rows go between the two calls.
        unsafe { self.as_mut().begin_remove_rows(&root, first as i32, last as i32) };
        self.as_mut().rust_mut().rows.drain(first..=last);
        // SAFETY: ends the removal begun above.
        unsafe { self.as_mut().end_remove_rows() };
    }

    fn move_up(mut self: Pin<&mut Self>, from: usize, to: usize) {
        let root = QModelIndex::default();
        // SAFETY: the move is ended right below; the row moves between the two calls.
        if unsafe { self.as_mut().begin_move_rows(&root, from as i32, from as i32, &root, to as i32) } {
            {
                let mut r = self.as_mut().rust_mut();
                let moved = r.rows.remove(from);
                r.rows.insert(to, moved);
            }
            // SAFETY: ends the move begun above.
            unsafe { self.as_mut().end_move_rows() };
        }
    }

    fn set(mut self: Pin<&mut Self>, i: usize, value: Value) {
        self.as_mut().rust_mut().rows[i].value = value;
        let root = QModelIndex::default();
        let at = self.index(i as i32, 0, &root);
        let mut roles = QList::<i32>::default();
        roles.append(ROW_ROLE);
        self.data_changed(&at, &at, &roles);
    }
}

impl cxx_qt::Initialize for qobject::TransferModel {
    fn initialize(mut self: Pin<&mut Self>) {
        self.as_mut().on_filter_changed(|m| m.show()).release();
        self.as_mut().on_sort_key_changed(|m| m.show()).release();
        self.as_mut().on_sort_desc_changed(|m| m.show()).release();
    }
}

/// Both lists from the node. Without a network the node has no list of downloads (503): the error says so. Uploads
/// that fail to come are left out.
fn fetch() -> Result<Vec<Row>, (String, i32)> {
    let ask = |path: &str| {
        let a = crate::conn().request(path, None);
        if (200..300).contains(&a.status) {
            Ok(a.body)
        } else {
            Err((crate::conn::error_text(a.status, &a.body), i32::from(a.status)))
        }
    };
    let downloads = ask("/api/downloads")?;
    let uploads = ask("/api/uploads").unwrap_or(Value::Null);
    Ok(rows_of(&downloads, &uploads))
}

/// The rows of both answers.
fn rows_of(downloads: &Value, uploads: &Value) -> Vec<Row> {
    let list = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out: Vec<Row> = Vec::new();
    let mut seen = HashSet::new();
    let rows = list(downloads, "downloads")
        .into_iter()
        .map(download_row)
        .chain(list(uploads, "uploads").into_iter().map(upload_row));
    for r in rows {
        if seen.insert(r.key.clone()) {
            out.push(r);
        }
    }
    out
}

fn num(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// A download job as a row: `d:<job>` (a download the node lost the job of: `o:<download>`).
fn download_row(j: Value) -> Row {
    let key = match j.get("id") {
        Some(Value::Number(n)) => format!("d:{n}"),
        Some(Value::String(s)) => format!("d:{s}"),
        _ => format!("o:{}", j.get("download").map(Value::to_string).unwrap_or_default()),
    };
    let state = text(&j, "state").to_owned();
    let total = num(&j, "bytes_total");
    let frac = match state.as_str() {
        "done" | "rebuilding" => 1.0,
        _ if total > 0.0 => (num(&j, "bytes_done") / total).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let running = state == "running";
    let value = json!({
        "key": key,
        "dir": "down",
        "id": j.get("id").cloned().unwrap_or(Value::Null),
        "name": text(&j, "title"),
        "release": j.get("version").cloned().unwrap_or(Value::Null),
        "size": j.get("size").cloned().unwrap_or(Value::Null),
        "done": j.get("bytes_done").cloned().unwrap_or(Value::Null),
        "frac": frac,
        "state": state,
        "down": if running { num(&j, "down_rate") } else { 0.0 },
        "up": num(&j, "up_rate"),
        "sent": num(&j, "uploaded"),
        "peers": num(&j, "peers"),
        "eta": if running { j.get("eta_secs").cloned().unwrap_or(Value::Null) } else { Value::Null },
        "added": num(&j, "added_ms"),
        "job": j,
    });
    Row { key, value }
}

/// An upload as a row: `u:<id>`.
fn upload_row(u: Value) -> Row {
    let key = format!("u:{}", text(&u, "id"));
    let release = u.get("release").filter(|r| r.is_object());
    let name = release.map(|r| text(r, "title")).unwrap_or_default();
    let peers = u.get("peers").and_then(Value::as_array).map_or(0, Vec::len);
    let value = json!({
        "key": key,
        "dir": "up",
        "id": u.get("id").cloned().unwrap_or(Value::Null),
        "name": name,
        "artist": release.map(|r| text(r, "artist")).unwrap_or_default(),
        "release": u.get("version").cloned().unwrap_or(Value::Null),
        "size": u.get("size").cloned().unwrap_or(Value::Null),
        "done": Value::Null,
        "frac": Value::Null,
        "state": text(&u, "state"),
        "down": 0,
        "up": num(&u, "up_rate"),
        "sent": num(&u, "sent"),
        "peers": peers,
        "eta": Value::Null,
        "added": num(&u, "started_ms"),
        "upload": u,
    });
    Row { key, value }
}

/// The filter a row belongs to (besides `all`).
fn group(v: &Value) -> &'static str {
    if text(v, "dir") == "up" {
        return "uploading";
    }
    match text(v, "state") {
        "running" | "rebuilding" | "orphaned" => "downloading",
        "paused" => "paused",
        "done" => "done",
        "failed" => "failed",
        "cancelled" => "cancelled",
        _ => "downloading",
    }
}

fn counts_of(all: &[Row]) -> Value {
    let mut n: HashMap<&str, usize> = FILTERS.iter().map(|f| (*f, 0)).collect();
    for r in all {
        *n.entry("all").or_default() += 1;
        *n.entry(group(&r.value)).or_default() += 1;
    }
    Value::Object(FILTERS.iter().map(|f| ((*f).to_owned(), json!(n[f]))).collect())
}

/// The order of the states in the State column.
fn state_rank(v: &Value) -> u8 {
    let up = text(v, "dir") == "up";
    match (up, text(v, "state")) {
        (false, "running" | "orphaned") => 0,
        (false, "rebuilding") => 1,
        (false, "paused") => 2,
        (false, "done") => 3,
        (false, "failed") => 4,
        (false, "cancelled") => 5,
        (true, "uploading") => 6,
        (true, _) => 7,
        _ => 8,
    }
}

/// A row's value in a column, for sorting: a number, else text; `None` (no value) sorts last either way.
enum SortValue {
    Num(f64),
    Text(String),
}

fn sort_value(v: &Value, key: &str) -> Option<SortValue> {
    let n = |k: &str| v.get(k).and_then(Value::as_f64).map(SortValue::Num);
    match key {
        "name" => Some(SortValue::Text(text(v, "name").to_lowercase())),
        "size" => n("size"),
        "progress" => n("frac"),
        "state" => Some(SortValue::Num(f64::from(state_rank(v)))),
        "down" => n("down"),
        "up" => n("up"),
        "sent" => n("sent"),
        "peers" => n("peers"),
        "eta" => n("eta"),
        _ => n("added"),
    }
}

fn compare(a: &Option<SortValue>, b: &Option<SortValue>) -> Ordering {
    match (a, b) {
        (Some(SortValue::Num(x)), Some(SortValue::Num(y))) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Some(SortValue::Text(x)), Some(SortValue::Text(y))) => x.cmp(y),
        (Some(SortValue::Num(_)), Some(SortValue::Text(_))) => Ordering::Less,
        (Some(SortValue::Text(_)), Some(SortValue::Num(_))) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// The rows of a filter, sorted by a column (rows without a value last; ties newest first).
fn view(all: &[Row], filter: &str, key: &str, desc: bool) -> Vec<Row> {
    let mut rows: Vec<(Option<SortValue>, f64, &Row)> = all
        .iter()
        .filter(|r| filter == "all" || filter.is_empty() || group(&r.value) == filter)
        .map(|r| (sort_value(&r.value, key), num(&r.value, "added"), r))
        .collect();
    rows.sort_by(|a, b| {
        let by = match (&a.0, &b.0) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            _ if desc => compare(&b.0, &a.0),
            _ => compare(&a.0, &b.0),
        };
        by.then_with(|| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal)).then_with(|| a.2.key.cmp(&b.2.key))
    });
    rows.into_iter().map(|(_, _, r)| r.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> Vec<Row> {
        let downloads = json!({"downloads": [
            {"id": 3, "title": "Beta", "state": "running", "bytes_done": 50, "bytes_total": 200, "size": 1000,
             "down_rate": 10, "up_rate": 2, "uploaded": 7, "peers": 2, "eta_secs": 15, "added_ms": 300, "version": "v3"},
            {"id": 2, "title": "alpha", "state": "done", "bytes_done": 0, "bytes_total": 0, "size": 500,
             "down_rate": 0, "eta_secs": null, "added_ms": 200, "version": "v2"},
            {"id": 1, "title": "Gamma", "state": "paused", "bytes_done": 10, "bytes_total": 100, "size": null,
             "down_rate": 5, "eta_secs": 9, "added_ms": 100},
            {"download": 9, "state": "orphaned"}
        ]});
        let uploads = json!({"uploads": [
            {"id": "ab", "version": "ab", "release": {"id": "e1", "title": "Delta", "artist": "D"}, "size": 800,
             "sent": 40, "up_rate": 4, "state": "uploading", "peers": [{"peer": "p"}], "started_ms": 250},
            {"id": "peer-x", "version": null, "release": null, "size": null, "sent": 1, "up_rate": 0,
             "state": "idle", "peers": [], "started_ms": 50}
        ]});
        rows_of(&downloads, &uploads)
    }

    fn keys(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.key.as_str()).collect()
    }

    #[test]
    fn rows_of_both_lists() {
        let all = world();
        assert_eq!(keys(&all), ["d:3", "d:2", "d:1", "o:9", "u:ab", "u:peer-x"]);
        let beta = &all[0].value;
        assert_eq!(beta["frac"], json!(0.25));
        assert_eq!(beta["down"], json!(10.0));
        assert_eq!(beta["eta"], json!(15));
        assert_eq!(beta["release"], json!("v3"));
        // Paused: no speed, no ETA; done: whole.
        assert_eq!(all[2].value["down"], json!(0.0));
        assert_eq!(all[2].value["eta"], Value::Null);
        assert_eq!(all[1].value["frac"], json!(1.0));
        let up = &all[4].value;
        assert_eq!(
            (up["dir"].as_str(), up["name"].as_str(), up["peers"].as_u64()),
            (Some("up"), Some("Delta"), Some(1))
        );
        assert_eq!(up["frac"], Value::Null);
    }

    #[test]
    fn filters_and_counts() {
        let all = world();
        let c = counts_of(&all);
        assert_eq!(
            c,
            json!({"all": 6, "downloading": 2, "paused": 1, "done": 1, "failed": 0, "cancelled": 0, "uploading": 2})
        );
        assert_eq!(keys(&view(&all, "uploading", "added", true)), ["u:ab", "u:peer-x"]);
        assert_eq!(keys(&view(&all, "downloading", "added", true)), ["d:3", "o:9"]);
    }

    #[test]
    fn sorts() {
        let all = world();
        // Newest first by default.
        assert_eq!(keys(&view(&all, "all", "added", true)), ["d:3", "u:ab", "d:2", "d:1", "u:peer-x", "o:9"]);
        assert_eq!(keys(&view(&all, "all", "name", false))[..4], ["u:peer-x", "o:9", "d:2", "d:3"]);
        // Rows without a size last, both ways.
        assert_eq!(keys(&view(&all, "all", "size", true))[..4], ["d:3", "u:ab", "d:2", "d:1"]);
        assert_eq!(keys(&view(&all, "all", "size", false))[..3], ["d:2", "u:ab", "d:3"]);
        // Only a running download has an ETA.
        assert_eq!(keys(&view(&all, "all", "eta", false))[..3], ["d:3", "u:ab", "d:2"]);
        assert_eq!(keys(&view(&all, "all", "state", false)), ["d:3", "o:9", "d:1", "d:2", "u:ab", "u:peer-x"]);
    }
}
