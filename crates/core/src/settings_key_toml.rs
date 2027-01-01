//! The TOML counterpart of [`settings_key`](crate::settings_key): adds one key and takes it back.
//!
//! Text in, text out: nothing here reads or writes a file. An edit only inserts or drops
//! whole lines, and is accepted only when the result parses to exactly the intended change.

use toml::{Table, Value};

use crate::settings_key::KeyError;

const BOM: char = '\u{feff}';

/// Returns the document with `path` set to `value`, or `None` when it already holds that value.
///
/// `value` is one line of TOML. A key that holds anything else is never overwritten.
pub fn add_key(document: &str, path: &[&str], value: &str) -> Result<Option<String>, KeyError> {
    let wanted = request(path, value)?;
    let (bom, body, table) = read(document)?;
    match lookup(&table, path)? {
        Some(held) if *held == wanted => return Ok(None),
        Some(_) => return Err(KeyError::ForeignValue),
        None => {}
    }
    let mut expected = table;
    insert(&mut expected, path, wanted)?;
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    // The top of the document first, then the line after each table header.
    let headers = body
        .split_inclusive('\n')
        .scan(0, |end, line| {
            *end += line.len();
            Some((*end, line))
        })
        .filter(|(_, line)| line.trim_start().starts_with('['))
        .map(|(end, _)| end);
    for at in std::iter::once(0).chain(headers) {
        let (before, after) = body.split_at(at);
        let gap = if before.is_empty() || before.ends_with('\n') {
            ""
        } else {
            newline
        };
        for skipped in 0..path.len() {
            let key = path[skipped..].join(".");
            let edited = format!("{before}{gap}{key} = {}{newline}{after}", value.trim());
            if edited.parse::<Table>().is_ok_and(|got| got == expected) {
                return Ok(Some(format!("{bom}{edited}")));
            }
        }
    }
    Err(KeyError::UnsupportedLayout)
}

/// Returns the document without `path`, or `None` when the key is not there.
///
/// The key goes, with any comment on its lines, only while it still holds `written`.
pub fn remove_key(
    document: &str,
    path: &[&str],
    written: &str,
) -> Result<Option<String>, KeyError> {
    let wanted = request(path, written)?;
    let (bom, body, table) = read(document)?;
    match lookup(&table, path)? {
        None => return Ok(None),
        Some(held) if *held != wanted => return Err(KeyError::ForeignValue),
        Some(_) => {}
    }
    // A parent left empty may stay (under its header) or go (with a dotted key).
    let mut kept = table;
    remove(&mut kept, path, false);
    let mut pruned = kept.clone();
    remove(&mut pruned, path, true);
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let leaf = path[path.len() - 1];
    for (start, line) in lines.iter().enumerate() {
        // A header or a comment is never part of the assignment, even if it names the key.
        if line.trim_start().starts_with(['#', '[']) || !line.contains(leaf) {
            continue;
        }
        // A tool may have rewritten the value over several lines.
        for end in start + 1..=lines.len() {
            // The cut must be the assignment itself, not the tail of an earlier value.
            if !is_assignment(&lines[start..end].concat(), path, &wanted) {
                continue;
            }
            let edited = lines[..start].concat() + &lines[end..].concat();
            if edited
                .parse::<Table>()
                .is_ok_and(|got| got == kept || got == pruned)
            {
                return Ok(Some(format!("{bom}{edited}")));
            }
        }
    }
    Err(KeyError::UnsupportedLayout)
}

/// Whether `text` alone sets the key, dotted from any table above it, and nothing else.
fn is_assignment(text: &str, path: &[&str], wanted: &Value) -> bool {
    text.parse::<Table>().is_ok_and(|got| {
        (0..path.len()).any(|skipped| {
            let mut only = Table::new();
            insert(&mut only, &path[skipped..], wanted.clone()).is_ok() && got == only
        })
    })
}

/// Checks the path holds only bare keys and the value is a single TOML value.
fn request(path: &[&str], value: &str) -> Result<Value, KeyError> {
    let bare = |key: &&str| {
        !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    if path.is_empty() || !path.iter().all(bare) || value.contains(['\n', '\r']) {
        return Err(KeyError::InvalidRequest);
    }
    format!("v = {value}")
        .parse::<Table>()
        .ok()
        .and_then(|mut table| table.remove("v"))
        .ok_or(KeyError::InvalidRequest)
}

fn read(document: &str) -> Result<(&str, &str, Table), KeyError> {
    let body = document.strip_prefix(BOM).unwrap_or(document);
    let table = body.parse().map_err(|_| KeyError::Unreadable)?;
    Ok((&document[..document.len() - body.len()], body, table))
}

fn lookup<'a>(table: &'a Table, path: &[&str]) -> Result<Option<&'a Value>, KeyError> {
    match (table.get(path[0]), &path[1..]) {
        (held, []) => Ok(held),
        (None, _) => Ok(None),
        (Some(Value::Table(child)), rest) => lookup(child, rest),
        (Some(_), _) => Err(KeyError::NotAnObject),
    }
}

fn insert(table: &mut Table, path: &[&str], value: Value) -> Result<(), KeyError> {
    if let [key] = path {
        table.insert((*key).to_owned(), value);
        return Ok(());
    }
    let child = table
        .entry(path[0])
        .or_insert_with(|| Value::Table(Table::new()));
    let child = child.as_table_mut().ok_or(KeyError::NotAnObject)?;
    insert(child, &path[1..], value)
}

fn remove(table: &mut Table, path: &[&str], prune: bool) {
    if let [key] = path {
        table.remove(*key);
    } else if let Some(Value::Table(child)) = table.get_mut(path[0]) {
        remove(child, &path[1..], prune);
        if prune && child.is_empty() {
            table.remove(path[0]);
        }
    }
}
