//! Comment lists of tags snapshots (`NAME=value`, raw bytes, SPEC §5): names, values by name, and replacing the
//! values of some names while every other comment keeps its bytes and its place (SPEC §12, tag fixes).

/// A comment's name in upper case, or `None` for a comment without `=`.
pub fn name(c: &[u8]) -> Option<String> {
    let eq = c.iter().position(|&b| b == b'=')?;
    Some(String::from_utf8_lossy(&c[..eq]).to_uppercase())
}

/// A comment's value: the bytes after the first `=` (all of it for a comment without `=`).
pub fn value(c: &[u8]) -> &[u8] {
    c.iter().position(|&b| b == b'=').map_or(c, |eq| &c[eq + 1..])
}

/// The values of each name (upper case), names in the order of their first comment, values in order. Comments
/// without `=` are left out.
pub fn by_name(comments: &[Vec<u8>]) -> Vec<(String, Vec<Vec<u8>>)> {
    let mut out: Vec<(String, Vec<Vec<u8>>)> = Vec::new();
    for c in comments {
        let Some(n) = name(c) else { continue };
        let v = value(c).to_vec();
        match out.iter_mut().find(|(k, _)| *k == n) {
            Some((_, vs)) => vs.push(v),
            None => out.push((n, vec![v])),
        }
    }
    out
}

/// The names (upper case) whose values, in order, differ between two comment lists.
pub fn changed_names(old: &[Vec<u8>], new: &[Vec<u8>]) -> Vec<String> {
    let (old, new) = (by_name(old), by_name(new));
    let get = |l: &[(String, Vec<Vec<u8>>)], n: &str| l.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut out = Vec::new();
    for (n, _) in old.iter().chain(&new) {
        if !out.contains(n) && get(&old, n) != get(&new, n) {
            out.push(n.clone());
        }
    }
    out
}

/// Whether two comment lists hold the same values for every name (the order of names may differ).
pub fn same_values(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    changed_names(a, b).is_empty()
}

/// `old` with the values of the names in `set` replaced. Each entry of `set` is a name as it should be spelled when
/// it is new, and its values in order (none: the name goes). A name already in `old` keeps its spelling and the place
/// of its first comment; its other comments go. New names come last, in the order of `set`. Every other comment,
/// those without `=` included, keeps its bytes and its place.
pub fn replace(old: &[Vec<u8>], set: &[(String, Vec<Vec<u8>>)]) -> Vec<Vec<u8>> {
    let upper: Vec<String> = set.iter().map(|(n, _)| n.to_uppercase()).collect();
    let mut done = vec![false; set.len()];
    let mut out = Vec::with_capacity(old.len());
    for c in old {
        let Some(n) = name(c) else {
            out.push(c.clone());
            continue;
        };
        let Some(i) = upper.iter().position(|u| *u == n) else {
            out.push(c.clone());
            continue;
        };
        if !done[i] {
            done[i] = true;
            let spelled = &c[..c.iter().position(|&b| b == b'=').unwrap_or(0)];
            for v in &set[i].1 {
                out.push([spelled, b"=", v].concat());
            }
        }
    }
    for (i, (n, values)) in set.iter().enumerate() {
        if !done[i] {
            for v in values {
                out.push([n.as_bytes(), b"=", v].concat());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<Vec<u8>> {
        items.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    #[test]
    fn replaces_only_the_names_set() {
        let old = list(&["title=A", "ARTIST=X", "noequals", "Artist=Y", "DATE=2020"]);
        let set = vec![
            ("ARTIST".to_string(), vec![b"Z".to_vec()]),
            ("Genre".to_string(), vec![b"G1".to_vec(), b"G2".to_vec()]),
            ("DATE".to_string(), vec![]),
        ];
        let new = replace(&old, &set);
        assert_eq!(new, list(&["title=A", "ARTIST=Z", "noequals", "Genre=G1", "Genre=G2"]));
        assert_eq!(changed_names(&old, &new), ["ARTIST", "DATE", "GENRE"]);
        assert!(same_values(&old, &replace(&old, &[])));
    }

    #[test]
    fn groups_by_name() {
        let l = list(&["a=1", "B=2", "A=3", "x"]);
        assert_eq!(
            by_name(&l),
            vec![("A".into(), vec![b"1".to_vec(), b"3".to_vec()]), ("B".into(), vec![b"2".to_vec()])]
        );
        assert!(same_values(&list(&["A=1", "B=2"]), &list(&["b=2", "a=1"])));
        assert!(!same_values(&list(&["A=1", "A=2"]), &list(&["A=2", "A=1"])));
    }
}
