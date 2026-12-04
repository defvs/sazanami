//! `PagedModel`: a QML list model over a list of the API (`/api/browse`, `/api/downloads`, …). Rows arrive a page at a
//! time as the view scrolls (`fetchMore`); `refresh()` loads the rows held again and changes them in place by key
//! (rows inserted, removed, moved or changed one by one), so that a view keeps its scroll position and its delegates.
//! Requests run on the worker threads; the GUI thread only applies the answers.
//!
//! In QML each row is one role, `row`: the JSON object of the API as a JS object (a delegate reads `model.row`, or
//! `modelData`).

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

    extern "C++Qt" {
        include!(<QtCore/QAbstractListModel>);
        #[qobject]
        type QAbstractListModel;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = QAbstractListModel]
        // The route with its query, without `offset` and `limit` ("" for no rows). Changing it starts again from
        // the first page.
        #[qproperty(QString, path)]
        // The fields that name a row, comma-separated, dotted for nested ones: `id`, `pcm_id,release.id`.
        #[qproperty(QString, key)]
        // Where the rows are in the answer, dotted: `items`, `downloads`, `tracks.items`.
        #[qproperty(QString, items)]
        // Rows asked for at a time.
        #[qproperty(i32, page_size, cxx_name = "pageSize")]
        // Whether the route takes `offset` and `limit` (else one request gets all the rows).
        #[qproperty(bool, paged)]
        // Rows held.
        #[qproperty(i32, count)]
        // Rows in the whole list (the answer's `total`, else the rows held).
        #[qproperty(i32, total)]
        // A request is running.
        #[qproperty(bool, loading)]
        // The first answer came: an empty list is empty, not loading.
        #[qproperty(bool, ready)]
        // The last request's error ("" when it went well) and its HTTP status (0: the node did not answer).
        #[qproperty(QString, error)]
        #[qproperty(i32, status)]
        // The last answer's other fields beside its list, as JSON text of an object (`/api/browse`: `formats`,
        // `reading`); "{}" when there are none.
        #[qproperty(QString, extra)]
        type PagedModel = super::PagedModelRust;

        /// Loads the rows held again and changes them in place.
        #[qinvokable]
        fn refresh(self: Pin<&mut PagedModel>);

        /// Starts again from the first page (the view goes back to the top).
        #[qinvokable]
        fn reload(self: Pin<&mut PagedModel>);

        /// The row at `index` (undefined past the end).
        #[qinvokable]
        fn get(self: &PagedModel, index: i32) -> QVariant;

        /// The key of the row at `index` ("" past the end).
        #[qinvokable]
        #[cxx_name = "keyAt"]
        fn key_at(self: &PagedModel, index: i32) -> QString;

        /// The index of the row with this key (-1 when it is not held).
        #[qinvokable]
        #[cxx_name = "indexOf"]
        fn index_of(self: &PagedModel, key: &QString) -> i32;

        /// Sets fields of the row with this key (JSON text of an object), until the next refresh brings the node's.
        #[qinvokable]
        fn patch(self: Pin<&mut PagedModel>, key: &QString, fields: &QString);

        /// Takes the row with this key out (until a refresh brings it back).
        #[qinvokable]
        #[cxx_name = "dropRow"]
        fn drop_row(self: Pin<&mut PagedModel>, key: &QString);

        /// Loads the next page now, when there is one and none is loading (a view near its end).
        #[qinvokable]
        #[cxx_name = "fetchNext"]
        fn fetch_next(self: Pin<&mut PagedModel>);

        /// A request failed: its message and HTTP status.
        #[qsignal]
        fn failed(self: Pin<&mut PagedModel>, message: QString, status: i32);

        /// An answer was applied.
        #[qsignal]
        fn loaded(self: Pin<&mut PagedModel>);
    }

    unsafe extern "RustQt" {
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &PagedModel, parent: &QModelIndex) -> i32;

        #[cxx_override]
        fn data(self: &PagedModel, index: &QModelIndex, role: i32) -> QVariant;

        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &PagedModel) -> QHash_i32_QByteArray;

        #[cxx_override]
        #[cxx_name = "canFetchMore"]
        fn can_fetch_more(self: &PagedModel, parent: &QModelIndex) -> bool;

        #[cxx_override]
        #[cxx_name = "fetchMore"]
        fn fetch_more(self: Pin<&mut PagedModel>, parent: &QModelIndex);
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(self: Pin<&mut PagedModel>, parent: &QModelIndex, first: i32, last: i32);
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut PagedModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(self: Pin<&mut PagedModel>, parent: &QModelIndex, first: i32, last: i32);
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut PagedModel>);
        #[inherit]
        #[cxx_name = "beginMoveRows"]
        unsafe fn begin_move_rows(
            self: Pin<&mut PagedModel>,
            source_parent: &QModelIndex,
            source_first: i32,
            source_last: i32,
            destination_parent: &QModelIndex,
            destination_child: i32,
        ) -> bool;
        #[inherit]
        #[cxx_name = "endMoveRows"]
        unsafe fn end_move_rows(self: Pin<&mut PagedModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut PagedModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut PagedModel>);
        #[inherit]
        fn index(self: &PagedModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
    }

    unsafe extern "RustQt" {
        #[qsignal]
        #[inherit]
        #[cxx_name = "dataChanged"]
        fn data_changed(
            self: Pin<&mut PagedModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for PagedModel {}
    impl cxx_qt::Initialize for PagedModel {}
}

use std::collections::HashSet;
use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QByteArray, QHash, QHashPair_i32_QByteArray, QList, QMap, QMapPair_QString_QVariant, QModelIndex};
use cxx_qt_lib::{QString, QVariant};
use serde_json::Value;

/// The one role: the row's object.
const ROW_ROLE: i32 = 0x0100 + 1;
/// The most rows one request asks for (the API's limit).
const MAX_LIMIT: usize = 500;

/// A row and its key.
struct Row {
    key: String,
    value: Value,
}

/// The Rust side of `PagedModel`.
pub struct PagedModelRust {
    path: QString,
    key: QString,
    items: QString,
    page_size: i32,
    paged: bool,
    count: i32,
    total: i32,
    loading: bool,
    ready: bool,
    error: QString,
    status: i32,
    extra: QString,
    rows: Vec<Row>,
    /// Bumped when the list starts again: answers to older requests are dropped.
    generation: u64,
    /// The offset of the next page, None at the end.
    next: Option<usize>,
    /// A refresh was asked while a request ran.
    refresh_again: bool,
    /// A restart is queued (several properties set at once start one request).
    restart_queued: bool,
}

impl Default for PagedModelRust {
    fn default() -> Self {
        Self {
            path: QString::default(),
            key: QString::from("id"),
            items: QString::from("items"),
            page_size: 100,
            paged: true,
            count: 0,
            total: 0,
            loading: false,
            ready: false,
            error: QString::default(),
            status: 0,
            extra: QString::from("{}"),
            rows: Vec::new(),
            generation: 0,
            next: None,
            refresh_again: false,
            restart_queued: false,
        }
    }
}

/// What one fetch brought.
struct Page {
    rows: Vec<Value>,
    total: Option<usize>,
    next: Option<usize>,
    /// The answer's other fields (of the last request), without `total` and `next`.
    extra: serde_json::Map<String, Value>,
}

/// A failed request: the message and the HTTP status.
struct Failure(String, i32);

impl qobject::PagedModel {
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

    fn can_fetch_more(&self, parent: &QModelIndex) -> bool {
        let r = self.rust();
        !parent.is_valid() && r.paged && r.ready && !r.loading && r.next.is_some() && !r.path.is_empty()
    }

    fn fetch_more(self: Pin<&mut Self>, parent: &QModelIndex) {
        if !self.can_fetch_more(parent) {
            return;
        }
        let offset = self.rust().next.unwrap_or(0);
        let limit = (self.rust().page_size.max(1) as usize).min(MAX_LIMIT);
        self.fetch(offset, limit, false);
    }

    fn fetch_next(self: Pin<&mut Self>) {
        self.fetch_more(&QModelIndex::default());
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

    fn patch(mut self: Pin<&mut Self>, key: &QString, fields: &QString) {
        let k = key.to_string();
        let Ok(Value::Object(f)) = serde_json::from_str::<Value>(&fields.to_string()) else {
            return;
        };
        let Some(i) = self.rust().rows.iter().position(|r| r.key == k) else {
            return;
        };
        {
            let mut r = self.as_mut().rust_mut();
            if let Value::Object(o) = &mut r.rows[i].value {
                for (name, v) in f {
                    o.insert(name, v);
                }
            }
        }
        self.changed(i);
    }

    fn drop_row(mut self: Pin<&mut Self>, key: &QString) {
        let k = key.to_string();
        let Some(i) = self.rust().rows.iter().position(|r| r.key == k) else {
            return;
        };
        self.as_mut().remove_range(i, i);
        let total = (*self.total() - 1).max(self.rust().rows.len() as i32);
        self.as_mut().set_total(total);
        self.sync_count();
    }

    fn reload(self: Pin<&mut Self>) {
        self.restart();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        if self.rust().path.is_empty() {
            return;
        }
        if self.rust().loading || self.rust().restart_queued {
            self.as_mut().rust_mut().refresh_again = true;
            return;
        }
        if !self.rust().ready {
            self.restart();
            return;
        }
        let page = (self.rust().page_size.max(1)) as usize;
        let want = if self.rust().paged { self.rust().rows.len().max(page) } else { 0 };
        self.fetch(0, want, true);
    }

    /// Asks for the rows from `offset` (`limit` of them: several requests when more than the API gives at once);
    /// `refresh`: they replace the rows held, in place.
    fn fetch(mut self: Pin<&mut Self>, offset: usize, limit: usize, refresh: bool) {
        let path = self.rust().path.to_string();
        let items = self.rust().items.to_string();
        let paged = self.rust().paged;
        let generation = self.rust().generation;
        self.as_mut().set_loading(true);
        let thread = self.qt_thread();
        crate::pool::run(move || {
            let got = if paged { pages(&path, &items, offset, limit) } else { one(&path, &items) };
            let _ = thread.queue(move |mut m| {
                if m.rust().generation != generation {
                    return;
                }
                m.as_mut().set_loading(false);
                match got {
                    Ok(page) => {
                        m.as_mut().set_error(QString::default());
                        m.as_mut().set_status(200);
                        if refresh || !paged {
                            m.as_mut().apply(page.rows);
                        } else {
                            m.as_mut().append(page.rows);
                        }
                        let held = m.rust().rows.len();
                        m.as_mut().rust_mut().next = if paged { page.next } else { None };
                        let total = page.total.unwrap_or(held).max(held);
                        m.as_mut().set_total(i32::try_from(total).unwrap_or(i32::MAX));
                        let extra = Value::Object(page.extra).to_string();
                        m.as_mut().set_extra(QString::from(&extra));
                        m.as_mut().sync_count();
                        m.as_mut().set_ready(true);
                        m.as_mut().loaded();
                    }
                    Err(Failure(message, status)) => {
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

    /// Starts again from the first page, once the properties set together are all set.
    fn restart(mut self: Pin<&mut Self>) {
        if self.rust().restart_queued {
            return;
        }
        self.as_mut().rust_mut().restart_queued = true;
        let thread = self.qt_thread();
        let _ = thread.queue(|mut m| {
            m.as_mut().rust_mut().restart_queued = false;
            m.as_mut().rust_mut().generation += 1;
            m.as_mut().rust_mut().next = None;
            m.as_mut().rust_mut().refresh_again = false;
            // SAFETY: the reset is ended right below, and the rows change only between the two calls.
            unsafe { m.as_mut().begin_reset_model() };
            m.as_mut().rust_mut().rows.clear();
            // SAFETY: ends the reset begun above.
            unsafe { m.as_mut().end_reset_model() };
            m.as_mut().set_total(0);
            m.as_mut().sync_count();
            m.as_mut().set_ready(false);
            m.as_mut().set_loading(false);
            m.as_mut().set_error(QString::default());
            if m.rust().path.is_empty() {
                return;
            }
            let limit = (m.rust().page_size.max(1) as usize).min(MAX_LIMIT);
            m.fetch(0, limit, false);
        });
    }

    fn sync_count(mut self: Pin<&mut Self>) {
        let n = self.rust().rows.len() as i32;
        if *self.count() != n {
            self.as_mut().set_count(n);
        }
    }

    fn key_spec(&self) -> Vec<String> {
        self.rust().key.to_string().split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()
    }

    /// Adds a page at the end, leaving out rows already held.
    fn append(mut self: Pin<&mut Self>, values: Vec<Value>) {
        let spec = self.key_spec();
        let mut seen: HashSet<String> = self.rust().rows.iter().map(|r| r.key.clone()).collect();
        let new: Vec<Row> = values
            .into_iter()
            .filter_map(|v| {
                let key = key_of(&v, &spec);
                seen.insert(key.clone()).then_some(Row { key, value: v })
            })
            .collect();
        if new.is_empty() {
            return;
        }
        let first = self.rust().rows.len();
        let last = first + new.len() - 1;
        let root = QModelIndex::default();
        // SAFETY: the insertion is ended right below; the rows are added between the two calls.
        unsafe { self.as_mut().begin_insert_rows(&root, first as i32, last as i32) };
        self.as_mut().rust_mut().rows.extend(new);
        // SAFETY: ends the insertion begun above.
        unsafe { self.as_mut().end_insert_rows() };
    }

    /// Makes the rows held the ones given, in their order, changing what differs only.
    fn apply(mut self: Pin<&mut Self>, values: Vec<Value>) {
        let spec = self.key_spec();
        let mut seen = HashSet::new();
        let new: Vec<Row> = values
            .into_iter()
            .filter_map(|v| {
                let key = key_of(&v, &spec);
                seen.insert(key.clone()).then_some(Row { key, value: v })
            })
            .collect();
        // Rows gone: removed, a run at a time from the end.
        let mut i = self.rust().rows.len();
        while i > 0 {
            i -= 1;
            if seen.contains(&self.rust().rows[i].key) {
                continue;
            }
            let mut j = i;
            while j > 0 && !seen.contains(&self.rust().rows[j - 1].key) {
                j -= 1;
            }
            self.as_mut().remove_range(j, i);
            i = j;
        }
        // Then in the new order: kept rows changed or moved up, new rows inserted a run at a time.
        let mut new = new.into_iter().peekable();
        let mut i = 0;
        while let Some(row) = new.next() {
            let held = self.rust().rows.get(i).map(|r| r.key == row.key);
            if held == Some(true) {
                if self.rust().rows[i].value != row.value {
                    self.as_mut().rust_mut().rows[i].value = row.value;
                    self.as_mut().changed(i);
                }
                i += 1;
                continue;
            }
            let later = self.rust().rows.iter().skip(i + 1).position(|r| r.key == row.key).map(|p| p + i + 1);
            if let Some(j) = later {
                let root = QModelIndex::default();
                // SAFETY: the move is ended right below; the row moves between the two calls.
                let ok = unsafe { self.as_mut().begin_move_rows(&root, j as i32, j as i32, &root, i as i32) };
                if ok {
                    {
                        let mut r = self.as_mut().rust_mut();
                        let moved = r.rows.remove(j);
                        r.rows.insert(i, moved);
                    }
                    // SAFETY: ends the move begun above.
                    unsafe { self.as_mut().end_move_rows() };
                }
                if self.rust().rows[i].value != row.value {
                    self.as_mut().rust_mut().rows[i].value = row.value;
                    self.as_mut().changed(i);
                }
                i += 1;
                continue;
            }
            // A run of rows not held.
            let mut run = vec![row];
            while let Some(next) = new.peek() {
                if self.rust().rows.iter().skip(i).any(|r| r.key == next.key) {
                    break;
                }
                run.extend(new.next());
            }
            let root = QModelIndex::default();
            let n = run.len();
            // SAFETY: the insertion is ended right below; the rows are added between the two calls.
            unsafe { self.as_mut().begin_insert_rows(&root, i as i32, (i + n - 1) as i32) };
            {
                let mut r = self.as_mut().rust_mut();
                let tail = r.rows.split_off(i);
                r.rows.extend(run);
                r.rows.extend(tail);
            }
            // SAFETY: ends the insertion begun above.
            unsafe { self.as_mut().end_insert_rows() };
            i += n;
        }
        let held = self.rust().rows.len();
        if held > i {
            self.as_mut().remove_range(i, held - 1);
        }
    }

    fn remove_range(mut self: Pin<&mut Self>, first: usize, last: usize) {
        let root = QModelIndex::default();
        // SAFETY: the removal is ended right below; the rows go between the two calls.
        unsafe { self.as_mut().begin_remove_rows(&root, first as i32, last as i32) };
        self.as_mut().rust_mut().rows.drain(first..=last);
        // SAFETY: ends the removal begun above.
        unsafe { self.as_mut().end_remove_rows() };
    }

    fn changed(self: Pin<&mut Self>, i: usize) {
        let root = QModelIndex::default();
        let at = self.index(i as i32, 0, &root);
        let mut roles = QList::<i32>::default();
        roles.append(ROW_ROLE);
        self.data_changed(&at, &at, &roles);
    }
}

impl cxx_qt::Initialize for qobject::PagedModel {
    fn initialize(mut self: Pin<&mut Self>) {
        self.as_mut().on_path_changed(|m| m.restart()).release();
        self.as_mut().on_key_changed(|m| m.restart()).release();
        self.as_mut().on_items_changed(|m| m.restart()).release();
        self.as_mut().on_paged_changed(|m| m.restart()).release();
    }
}

/// The value at a dotted path.
fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').filter(|p| !p.is_empty()).try_fold(v, |v, p| v.get(p))
}

/// A row's key: its key fields' values joined by `/` (an empty spec: the whole row).
fn key_of(v: &Value, spec: &[String]) -> String {
    if spec.is_empty() {
        return v.to_string();
    }
    let parts: Vec<String> = spec
        .iter()
        .map(|f| match at(v, f) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(x) => x.to_string(),
        })
        .collect();
    parts.join("/")
}

fn with_page(path: &str, offset: usize, limit: usize) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("{path}{sep}offset={offset}&limit={limit}")
}

fn ask(path: &str) -> Result<Value, Failure> {
    let a = crate::conn().request(path, None);
    if (200..300).contains(&a.status) {
        Ok(a.body)
    } else {
        Err(Failure(crate::conn::error_text(a.status, &a.body), i32::from(a.status)))
    }
}

/// The list in one answer.
fn list_of(v: &Value, items: &str) -> Vec<Value> {
    match at(v, items) {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    }
}

/// The fields of an answer beside its list (`items` dotted), without `total` and `next`.
fn others(v: &Value, items: &str) -> serde_json::Map<String, Value> {
    let (parent, last) = match items.rsplit_once('.') {
        Some((p, last)) => (at(v, p), last),
        None => (Some(v), items),
    };
    let mut m = parent.and_then(Value::as_object).cloned().unwrap_or_default();
    for k in [last, "total", "next"] {
        m.remove(k);
    }
    m
}

/// Every row of a route that does not page.
fn one(path: &str, items: &str) -> Result<Page, Failure> {
    let v = ask(path)?;
    let rows = list_of(&v, items);
    let total = Some(rows.len());
    let extra = others(&v, items);
    Ok(Page { rows, total, next: None, extra })
}

/// `limit` rows from `offset`, in requests of at most `MAX_LIMIT`.
fn pages(path: &str, items: &str, offset: usize, limit: usize) -> Result<Page, Failure> {
    let mut rows = Vec::new();
    let mut total = None;
    let mut extra = serde_json::Map::new();
    let mut next = Some(offset);
    while let Some(from) = next {
        let want = limit.saturating_sub(rows.len());
        if want == 0 {
            break;
        }
        let v = ask(&with_page(path, from, want.min(MAX_LIMIT)))?;
        let got = list_of(&v, items);
        extra = others(&v, items);
        // The answer's `total` and `next` sit beside its list.
        let parent = items.rsplit_once('.').and_then(|(p, _)| at(&v, p)).unwrap_or(&v);
        total = parent.get("total").and_then(Value::as_u64).map(|t| t as usize).or(total);
        let n = got.len();
        rows.extend(got);
        next = match parent.get("next") {
            Some(Value::Number(x)) => x.as_u64().map(|x| x as usize),
            Some(_) => None,
            // No `next`: more when the page was full and the total says so.
            None => {
                let end = from + n;
                (n > 0 && total.is_none_or(|t| end < t)).then_some(end)
            }
        };
        if n == 0 {
            next = None;
        }
    }
    Ok(Page { rows, total, next, extra })
}

/// A JSON value as a QVariant: objects as QVariantMap, arrays as QVariantList (JS objects and arrays in QML), null as
/// an invalid QVariant (undefined in QML).
pub fn to_variant(v: &Value) -> QVariant {
    match v {
        Value::Null => QVariant::default(),
        Value::Bool(b) => QVariant::from(b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => QVariant::from(&i),
            None => QVariant::from(&n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => QVariant::from(&QString::from(s.as_str())),
        Value::Array(a) => {
            let mut l = QList::<QVariant>::default();
            l.reserve(a.len() as isize);
            for x in a {
                l.append(to_variant(x));
            }
            QVariant::from(&l)
        }
        Value::Object(o) => {
            let mut m = QMap::<QMapPair_QString_QVariant>::default();
            for (k, x) in o {
                m.insert(QString::from(k.as_str()), to_variant(x));
            }
            QVariant::from(&m)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_from_fields() {
        let v = json!({"pcm_id": "ab", "release": {"id": "r1"}, "n": 3});
        assert_eq!(key_of(&v, &["pcm_id".into(), "release.id".into()]), "ab/r1");
        assert_eq!(key_of(&v, &["n".into()]), "3");
        assert_eq!(key_of(&v, &["missing".into()]), "");
    }

    #[test]
    fn page_query() {
        assert_eq!(with_page("/api/browse?kind=tracks", 100, 50), "/api/browse?kind=tracks&offset=100&limit=50");
        assert_eq!(with_page("/api/downloads", 0, 10), "/api/downloads?offset=0&limit=10");
    }

    #[test]
    fn fields_beside_the_list() {
        let v = json!({"items": [1], "total": 1, "next": null, "formats": ["16/44.1"], "reading": true});
        assert_eq!(Value::Object(others(&v, "items")), json!({"formats": ["16/44.1"], "reading": true}));
        let v = json!({"name": "A", "tracks": {"items": [], "total": 0, "next": null, "more": 1}});
        assert_eq!(Value::Object(others(&v, "tracks.items")), json!({"more": 1}));
        assert_eq!(Value::Object(others(&json!([1, 2]), "items")), json!({}));
    }
}
