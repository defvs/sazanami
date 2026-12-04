//! Lists that change in place: `apply` turns the rows a view holds into new ones by key, with as few inserts,
//! removals, moves and changes as it can, so that the view keeps its scroll position, its delegates and its current
//! row. `RowsModel` is such a list filled from QML (JSON text) and sorted by a field: the Downloads tab's peers and
//! files of the selected row, which change every second.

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
        // The field that names a row, dotted ("" for the row's place in the list).
        #[qproperty(QString, key)]
        // The field to sort by ("" for the order given) and its direction.
        #[qproperty(QString, sort_key, cxx_name = "sortKey")]
        #[qproperty(bool, sort_desc, cxx_name = "sortDesc")]
        #[qproperty(i32, count)]
        // Always false: the rows are given, not fetched (tables ask every model).
        #[qproperty(bool, loading)]
        type RowsModel = super::RowsModelRust;

        /// Makes the rows these (JSON text of an array of objects), changing what differs only.
        #[qinvokable]
        #[cxx_name = "setJson"]
        fn set_json(self: Pin<&mut RowsModel>, rows: &QString);

        /// The row at `index` (undefined past the end).
        #[qinvokable]
        fn get(self: &RowsModel, index: i32) -> QVariant;

        /// The key of the row at `index` ("" past the end).
        #[qinvokable]
        #[cxx_name = "keyAt"]
        fn key_at(self: &RowsModel, index: i32) -> QString;

        /// The index of the row with this key (-1 when there is none).
        #[qinvokable]
        #[cxx_name = "indexOf"]
        fn index_of(self: &RowsModel, key: &QString) -> i32;

        /// Every row is here: nothing more to load.
        #[qinvokable]
        #[cxx_name = "fetchNext"]
        fn fetch_next(self: Pin<&mut RowsModel>);
    }

    unsafe extern "RustQt" {
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &RowsModel, parent: &QModelIndex) -> i32;

        #[cxx_override]
        fn data(self: &RowsModel, index: &QModelIndex, role: i32) -> QVariant;

        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &RowsModel) -> QHash_i32_QByteArray;
    }

    unsafe extern "RustQt" {
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(self: Pin<&mut RowsModel>, parent: &QModelIndex, first: i32, last: i32);
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut RowsModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(self: Pin<&mut RowsModel>, parent: &QModelIndex, first: i32, last: i32);
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut RowsModel>);
        #[inherit]
        #[cxx_name = "beginMoveRows"]
        unsafe fn begin_move_rows(
            self: Pin<&mut RowsModel>,
            source_parent: &QModelIndex,
            source_first: i32,
            source_last: i32,
            destination_parent: &QModelIndex,
            destination_child: i32,
        ) -> bool;
        #[inherit]
        #[cxx_name = "endMoveRows"]
        unsafe fn end_move_rows(self: Pin<&mut RowsModel>);
        #[inherit]
        fn index(self: &RowsModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
    }

    unsafe extern "RustQt" {
        #[qsignal]
        #[inherit]
        #[cxx_name = "dataChanged"]
        fn data_changed(
            self: Pin<&mut RowsModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Initialize for RowsModel {}
}

use std::cmp::Ordering;
use std::collections::HashSet;
use std::pin::Pin;

use cxx_qt::CxxQtType;
use cxx_qt_lib::{QByteArray, QHash, QHashPair_i32_QByteArray, QList, QModelIndex, QString, QVariant};
use serde_json::Value;

use crate::model::to_variant;

/// The one role of these lists: the row's object.
pub const ROW_ROLE: i32 = 0x0100 + 1;

/// A row and its key.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: String,
    pub value: Value,
}

/// A list model whose rows change one by one.
pub trait ListHost {
    /// The rows held.
    fn held(&self) -> &[Row];
    /// Inserts rows at `at`.
    fn insert(self: Pin<&mut Self>, at: usize, rows: Vec<Row>);
    /// Removes rows `first..=last`.
    fn remove(self: Pin<&mut Self>, first: usize, last: usize);
    /// Moves the row at `from` up to `to` (`to` < `from`).
    fn move_up(self: Pin<&mut Self>, from: usize, to: usize);
    /// Sets the value of the row at `i` (it differs).
    fn set(self: Pin<&mut Self>, i: usize, value: Value);
}

/// Makes the rows held the ones given, in their order, changing what differs only.
pub fn apply<M: ListHost>(mut m: Pin<&mut M>, new: Vec<Row>) {
    let mut seen = HashSet::new();
    let new: Vec<Row> = new.into_iter().filter(|r| seen.insert(r.key.clone())).collect();
    // Rows gone: removed, a run at a time from the end.
    let mut i = m.held().len();
    while i > 0 {
        i -= 1;
        if seen.contains(&m.held()[i].key) {
            continue;
        }
        let mut j = i;
        while j > 0 && !seen.contains(&m.held()[j - 1].key) {
            j -= 1;
        }
        m.as_mut().remove(j, i);
        i = j;
    }
    // Then in the new order: kept rows changed or moved up, new rows inserted a run at a time.
    let mut new = new.into_iter().peekable();
    let mut i = 0;
    while let Some(row) = new.next() {
        let at = if m.held().get(i).is_some_and(|r| r.key == row.key) {
            Some(i)
        } else {
            m.held().iter().skip(i + 1).position(|r| r.key == row.key).map(|p| p + i + 1)
        };
        if let Some(j) = at {
            if j != i {
                m.as_mut().move_up(j, i);
            }
            if m.held()[i].value != row.value {
                m.as_mut().set(i, row.value);
            }
            i += 1;
            continue;
        }
        // A run of rows not held.
        let mut run = vec![row];
        while let Some(next) = new.peek() {
            if m.held().iter().skip(i).any(|r| r.key == next.key) {
                break;
            }
            run.extend(new.next());
        }
        let n = run.len();
        m.as_mut().insert(i, run);
        i += n;
    }
    let held = m.held().len();
    if held > i {
        m.as_mut().remove(i, held - 1);
    }
}

/// The value at a dotted path.
pub fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').filter(|p| !p.is_empty()).try_fold(v, |v, p| v.get(p))
}

/// A key from a field's value.
fn key_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(x) => x.to_string(),
    }
}

/// Orders two values of a field: numbers by value, text without case; a missing value last.
pub fn order(a: Option<&Value>, b: Option<&Value>, desc: bool) -> Ordering {
    let a = a.filter(|v| !v.is_null());
    let b = b.filter(|v| !v.is_null());
    let by = |x: &Value, y: &Value| match (x, y) {
        (Value::Number(x), Value::Number(y)) => {
            x.as_f64().unwrap_or(0.0).partial_cmp(&y.as_f64().unwrap_or(0.0)).unwrap_or(Ordering::Equal)
        }
        (Value::String(x), Value::String(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Number(_), _) => Ordering::Less,
        (_, Value::Number(_)) => Ordering::Greater,
        _ => Ordering::Equal,
    };
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) if desc => by(y, x),
        (Some(x), Some(y)) => by(x, y),
    }
}

/// The rows of a JSON array with their keys, sorted by a field (stable).
fn rows_from(list: Vec<Value>, key: &str, sort: &str, desc: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = list
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let key = if key.is_empty() { i.to_string() } else { key_text(at(&v, key)) };
            Row { key, value: v }
        })
        .collect();
    if !sort.is_empty() {
        rows.sort_by(|a, b| order(at(&a.value, sort), at(&b.value, sort), desc));
    }
    rows
}

/// The Rust side of `RowsModel`.
pub struct RowsModelRust {
    key: QString,
    sort_key: QString,
    sort_desc: bool,
    count: i32,
    loading: bool,
    /// The rows as given (before sorting).
    given: Vec<Value>,
    rows: Vec<Row>,
}

impl Default for RowsModelRust {
    fn default() -> Self {
        Self {
            key: QString::from("id"),
            sort_key: QString::default(),
            sort_desc: false,
            count: 0,
            loading: false,
            given: Vec::new(),
            rows: Vec::new(),
        }
    }
}

impl qobject::RowsModel {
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

    fn fetch_next(self: Pin<&mut Self>) {}

    fn set_json(mut self: Pin<&mut Self>, rows: &QString) {
        let list = match serde_json::from_str::<Value>(&rows.to_string()) {
            Ok(Value::Array(a)) => a,
            _ => Vec::new(),
        };
        self.as_mut().rust_mut().given = list;
        self.show();
    }

    fn show(mut self: Pin<&mut Self>) {
        let r = self.rust();
        let rows = rows_from(r.given.clone(), &r.key.to_string(), &r.sort_key.to_string(), r.sort_desc);
        apply(self.as_mut(), rows);
        let n = self.rust().rows.len() as i32;
        if *self.count() != n {
            self.as_mut().set_count(n);
        }
    }
}

impl ListHost for qobject::RowsModel {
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

impl cxx_qt::Initialize for qobject::RowsModel {
    fn initialize(mut self: Pin<&mut Self>) {
        self.as_mut().on_key_changed(|m| m.show()).release();
        self.as_mut().on_sort_key_changed(|m| m.show()).release();
        self.as_mut().on_sort_desc_changed(|m| m.show()).release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A list without a view: what `apply` does to it.
    #[derive(Default)]
    struct Plain {
        rows: Vec<Row>,
        ops: Vec<String>,
    }

    impl ListHost for Plain {
        fn held(&self) -> &[Row] {
            &self.rows
        }
        fn insert(mut self: Pin<&mut Self>, at: usize, rows: Vec<Row>) {
            self.ops.push(format!("insert {at}+{}", rows.len()));
            let tail = self.rows.split_off(at);
            self.rows.extend(rows);
            self.rows.extend(tail);
        }
        fn remove(mut self: Pin<&mut Self>, first: usize, last: usize) {
            self.ops.push(format!("remove {first}..{last}"));
            self.rows.drain(first..=last);
        }
        fn move_up(mut self: Pin<&mut Self>, from: usize, to: usize) {
            self.ops.push(format!("move {from}>{to}"));
            let r = self.rows.remove(from);
            self.rows.insert(to, r);
        }
        fn set(mut self: Pin<&mut Self>, i: usize, value: Value) {
            self.ops.push(format!("set {i}"));
            self.rows[i].value = value;
        }
    }

    fn rows(spec: &[(&str, i64)]) -> Vec<Row> {
        spec.iter().map(|(k, v)| Row { key: (*k).into(), value: json!(v) }).collect()
    }

    #[test]
    fn changes_in_place() {
        let mut p = Plain { rows: rows(&[("a", 1), ("b", 2), ("c", 3), ("d", 4)]), ops: vec![] };
        let want = rows(&[("d", 4), ("a", 1), ("e", 5), ("f", 6), ("c", 30)]);
        apply(Pin::new(&mut p), want.clone());
        assert_eq!(p.rows, want);
        assert_eq!(p.ops, ["remove 1..1", "move 2>0", "insert 2+2", "set 4"]);
        // The same rows again: nothing to do.
        p.ops.clear();
        apply(Pin::new(&mut p), want.clone());
        assert!(p.ops.is_empty());
        apply(Pin::new(&mut p), vec![]);
        assert!(p.rows.is_empty());
    }

    #[test]
    fn keys_and_sorts() {
        let list = vec![json!({"p": "x", "n": 2}), json!({"p": "Y", "n": null}), json!({"p": "a", "n": 10})];
        let keys = |r: &[Row]| r.iter().map(|r| r.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&rows_from(list.clone(), "p", "", false)), ["x", "Y", "a"]);
        assert_eq!(keys(&rows_from(list.clone(), "", "", false)), ["0", "1", "2"]);
        assert_eq!(keys(&rows_from(list.clone(), "p", "p", false)), ["a", "x", "Y"]);
        assert_eq!(keys(&rows_from(list.clone(), "p", "n", false)), ["x", "a", "Y"]);
        // Without a value: last, both ways.
        assert_eq!(keys(&rows_from(list, "p", "n", true)), ["a", "x", "Y"]);
    }
}
