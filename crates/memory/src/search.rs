//! Searching the encrypted records within a time limit.
//!
//! A word is a run of letters and digits, compared whole, without case or accents. An event
//! matches when its title and body have every word; its session is the result.

use crate::store::{Filter, MemoryError, Record, Store};
use ads_core::instructions_manifest::is_unsafe_char;
use ads_core::memory_layers::{Search, SearchEngine};
use ads_storage::StorageError;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// Events decrypted between two looks at the clock.
const BATCH: u32 = 32;
pub const DEFAULT_EXCERPT_CHARS: usize = 160;

/// Where an unfinished search continues. Written down with serde, it also works in another process.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// Time of the last event examined; the search continues with the older ones.
    pub time_ms: i64,
    id: String,
    /// Sessions already given, so that their older events do not repeat them.
    sessions: BTreeSet<String>,
}

impl fmt::Debug for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cursor { .. }")
    }
}

#[derive(Clone)]
pub struct Query {
    pub text: String,
    pub filter: Filter,
    /// `Found::next` of the search to continue, which had the same text and filter.
    pub after: Option<Cursor>,
    /// Longest excerpt, without the marks of a cut.
    pub excerpt_chars: usize,
}

impl Query {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            filter: Filter::default(),
            after: None,
            excerpt_chars: DEFAULT_EXCERPT_CHARS,
        }
    }
}

impl fmt::Debug for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Query { .. }")
    }
}

/// A session, shown by its newest event that has every word.
#[derive(Clone, PartialEq, Eq)]
pub struct Hit {
    pub session: String,
    pub time_ms: i64,
    pub tool: String,
    /// As recorded, because callers compare it. Whoever shows it must first replace the line
    /// feeds and every character that `ads_core::instructions_manifest::is_unsafe_char` refuses.
    pub folder: Option<String>,
    /// Decrypted text around the first word found, in one line.
    pub excerpt: String,
}

impl fmt::Debug for Hit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Hit { .. }")
    }
}

#[derive(Debug)]
pub struct Found {
    /// Newest first.
    pub sessions: Vec<Hit>,
    /// Where to continue, always older than `Query::after`. `None` when nothing is left to
    /// examine, or nothing in this index when `index_ended`.
    pub next: Option<Cursor>,
    /// The time limit left older events out of the index, and it has nothing more to give: the
    /// next index must be built. Always `false` for `search`, which builds its own.
    pub index_ended: bool,
}

/// Searches with the engine and the limits of the policy. Each call examines at least one batch,
/// so continuing always advances.
///
/// The time limit is looked at between batches, never inside one, because stopping a query would
/// lose the place to continue from. With a filter that matches almost nothing, one batch reads
/// the whole store and can pass the limit; the result is still right.
pub fn search(store: &Store, limits: &Search, query: &Query) -> Result<Found, MemoryError> {
    let time_limit = Duration::from_millis(limits.time_limit_ms.into());
    match limits.engine {
        SearchEngine::Scan => scan(store, query, limits.limit, time_limit),
        SearchEngine::Memory => {
            query_words(&query.text, limits.limit)?;
            let index = Index::build(store, &query.filter, query.after.as_ref(), time_limit)?;
            let found = index.find(store, query, limits.limit)?;
            Ok(Found {
                index_ended: false,
                ..found
            })
        }
    }
}

fn scan(
    store: &Store,
    query: &Query,
    limit: u32,
    time_limit: Duration,
) -> Result<Found, MemoryError> {
    let words = query_words(&query.text, limit)?;
    let mut given = Given::new(query, limit);
    let after = query.after.as_ref();
    let end = each_event(store, &query.filter, after, time_limit, |record| {
        if given.has(&record.session) {
            return Ok(true);
        }
        let text = searched_text(&record);
        Ok(match first_match(&text, &words) {
            Some(at) => given.add(record, &text, at),
            None => true,
        })
    })?;
    Ok(given.finish(end))
}

/// Time and id of an event, which are also its place in the order of the search.
type Place = (i64, String);

/// Decrypts the events after the cursor, newest first, until `visit` returns `false` or the time
/// is over. Gives the last event visited, or `None` when there are no more.
fn each_event(
    store: &Store,
    filter: &Filter,
    after: Option<&Cursor>,
    time_limit: Duration,
    mut visit: impl FnMut(Record) -> Result<bool, MemoryError>,
) -> Result<Option<Place>, MemoryError> {
    let start = Instant::now();
    let mut last = after.map(|cursor| (cursor.time_ms, cursor.id.clone()));
    loop {
        let after = last.as_ref().map(|(time_ms, id)| (*time_ms, id.as_str()));
        let batch = store.page(filter, after, BATCH)?;
        let complete = batch.len() < BATCH as usize;
        for record in batch {
            let place = (record.time_ms, record.id.clone());
            if !visit(record)? {
                return Ok(Some(place));
            }
            last = Some(place);
        }
        if complete {
            return Ok(None);
        }
        if start.elapsed() >= time_limit {
            return Ok(last);
        }
    }
}

/// The sessions given by this search and by the ones it continues.
struct Given {
    hits: Vec<Hit>,
    sessions: BTreeSet<String>,
    limit: usize,
    excerpt_chars: usize,
}

impl Given {
    fn new(query: &Query, limit: u32) -> Self {
        let sessions = query.after.as_ref().map(|cursor| cursor.sessions.clone());
        Self {
            hits: Vec::new(),
            sessions: sessions.unwrap_or_default(),
            limit: limit as usize,
            excerpt_chars: query.excerpt_chars,
        }
    }

    fn has(&self, session: &str) -> bool {
        self.sessions.contains(session)
    }

    /// Whether there is room for one more afterwards.
    fn add(&mut self, record: Record, text: &str, at: usize) -> bool {
        self.sessions.insert(record.session.clone());
        self.hits.push(Hit {
            session: record.session,
            time_ms: record.time_ms,
            tool: record.tool,
            folder: record.folder,
            excerpt: excerpt(text, at, self.excerpt_chars),
        });
        self.hits.len() < self.limit
    }

    fn finish(self, end: Option<Place>) -> Found {
        let sessions = self.sessions;
        Found {
            sessions: self.hits,
            next: end.map(|(time_ms, id)| Cursor {
                time_ms,
                id,
                sessions,
            }),
            index_ended: false,
        }
    }
}

/// The words of the events in memory, for the searches of one command. Never on disk.
pub struct Index {
    connection: Connection,
    /// Place and session of each event; the first one is row 1 of the index.
    events: Vec<(Place, String)>,
    /// The last event indexed, when the time limit left older ones out.
    end: Option<Place>,
}

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Index { .. }")
    }
}

impl Index {
    /// Indexes the events of the filter after the cursor, newest first, within the time limit,
    /// which has the same exception as in `search`. Closing the index comes after the limit.
    pub fn build(
        store: &Store,
        filter: &Filter,
        after: Option<&Cursor>,
        time_limit: Duration,
    ) -> Result<Self, MemoryError> {
        let connection = Connection::open_in_memory()?;
        connection.pragma_update(None, "temp_store", "MEMORY")?;
        let temporary: i64 = connection.pragma_query_value(None, "temp_store", |r| r.get(0))?;
        if temporary != 2 {
            return Err(StorageError::PragmaMismatch.into());
        }
        // Only which event has which word: no text, no positions. The words arrive already
        // plain and separated by spaces, which this tokenizer keeps as they are.
        // Gathering 64 MiB of words before each merge builds a large index faster.
        connection.execute_batch(
            "CREATE VIRTUAL TABLE word USING fts5
                 (text, content = '', detail = none, columnsize = 0, tokenize = 'ascii');
             INSERT INTO word (word, rank) VALUES ('hashsize', 67108864);
             BEGIN",
        )?;
        let (mut events, mut plain) = (Vec::new(), String::new());
        let end = {
            let mut insert =
                connection.prepare("INSERT INTO word (rowid, text) VALUES (?1, ?2)")?;
            each_event(store, filter, after, time_limit, |record| {
                plain.clear();
                each_word(&searched_text(&record), |_, word| {
                    plain.push_str(word);
                    plain.push(' ');
                    true
                });
                events.push(((record.time_ms, record.id), record.session));
                insert.execute((events.len() as i64, &plain))?;
                Ok(true)
            })?
        };
        connection.execute_batch("COMMIT")?;
        Ok(Self {
            connection,
            events,
            end,
        })
    }

    /// Up to `limit` sessions after the cursor of the query. The filter is the one of the index.
    ///
    /// To read everything, after each page move `Query::after` to `next` if there is one, then
    /// build the next index from `Query::after` if `index_ended`, or stop if `next` was `None`.
    pub fn find(&self, store: &Store, query: &Query, limit: u32) -> Result<Found, MemoryError> {
        let words = query_words(&query.text, limit)?;
        let mut given = Given::new(query, limit);
        let skipped = query.after.as_ref().map_or(0, |cursor| {
            let after = (cursor.time_ms, cursor.id.as_str());
            self.events
                .partition_point(|((time_ms, id), _)| (*time_ms, id.as_str()) >= after)
        });
        // Every word is in quotes and has only letters and digits, so none is an operator.
        let quoted: Vec<_> = words.iter().map(|word| format!("\"{word}\"")).collect();
        let sql = "SELECT rowid FROM word WHERE word MATCH ?1 AND rowid > ?2 ORDER BY rowid";
        let mut matches = self.connection.prepare(sql)?;
        let mut rows = matches.query((quoted.join(" "), skipped as i64))?;
        while let Some(row) = rows.next()? {
            let (place, session) = &self.events[row.get::<_, i64>(0)? as usize - 1];
            if given.has(session) {
                continue;
            }
            // Deleted by its owner since the index was built.
            let Some(record) = event_at(store, place)? else {
                continue;
            };
            let text = searched_text(&record);
            // The index cuts very long words, so it can give an event without the word.
            let Some(at) = first_match(&text, &words) else {
                continue;
            };
            if !given.add(record, &text, at) {
                return Ok(Found {
                    index_ended: self.end.as_ref() == Some(place),
                    ..given.finish(Some(place.clone()))
                });
            }
        }
        // Nothing to give when the query is already at the end of the index, or past it.
        let end = self.end.clone().filter(|_| skipped < self.events.len());
        Ok(Found {
            index_ended: self.end.is_some(),
            ..given.finish(end)
        })
    }
}

fn event_at(store: &Store, (time_ms, id): &Place) -> Result<Option<Record>, MemoryError> {
    // No text sorts between an id and the same id with a zero, so the next event is this one.
    let after = format!("{id}\0");
    let page = store.page(&Filter::default(), Some((*time_ms, &after)), 1)?;
    Ok(page.into_iter().find(|record| record.id == *id))
}

fn searched_text(record: &Record) -> String {
    format!("{}\n{}", record.title, record.body)
}

/// The different words of a search, which needs room for at least one session.
fn query_words(text: &str, limit: u32) -> Result<Vec<String>, MemoryError> {
    if limit == 0 {
        return Err(MemoryError::InvalidField("limit"));
    }
    let mut words = BTreeSet::new();
    each_word(text, |_, word| {
        words.insert(word.to_owned());
        true
    });
    if words.is_empty() {
        return Err(MemoryError::InvalidField("text"));
    }
    Ok(words.into_iter().collect())
}

/// Where the first of the words is, when the text has all of them.
fn first_match(text: &str, words: &[String]) -> Option<usize> {
    let (mut missing, mut first) = (words.iter().collect::<Vec<_>>(), None);
    each_word(text, |at, word| {
        if let Some(found) = missing.iter().position(|missing| *missing == word) {
            missing.swap_remove(found);
            first.get_or_insert(at);
        }
        !missing.is_empty()
    });
    first.filter(|_| missing.is_empty())
}

/// Gives the start of each word and its plain form, until `visit` returns `false`.
fn each_word(text: &str, mut visit: impl FnMut(usize, &str) -> bool) {
    let (mut word, mut start) = (String::new(), 0);
    for (at, c) in text.char_indices() {
        if c.is_alphanumeric() {
            if word.is_empty() {
                start = at;
            }
            if c.is_ascii() {
                word.push(c.to_ascii_lowercase());
            } else {
                word.extend(c.to_lowercase().filter(|c| !is_mark(*c)).map(plain));
            }
        } else if !is_mark(c) && !word.is_empty() {
            if !visit(start, &word) {
                return;
            }
            word.clear();
        }
    }
    if !word.is_empty() {
        visit(start, &word);
    }
}

/// An accent written apart from its letter.
fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// The letter without its accents.
fn plain(c: char) -> char {
    static PLAIN: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
        let groups = ACCENTED.split_whitespace();
        let pairs = groups.flat_map(|group| {
            let plain = group.chars().next();
            group.chars().zip(plain.into_iter().cycle())
        });
        pairs.collect()
    });
    PLAIN.get(&c).copied().unwrap_or(c)
}

/// Groups of a letter and its accented forms: the lowercase Latin, Greek and Cyrillic letters
/// that Unicode decomposes into a letter and accents, and the final sigma. Polytonic Greek is
/// not covered.
const ACCENTED: &str = "\
    aàáâãäåāăąǎǟǡǻȁȃȧḁạảấầẩẫậắằẳẵặ bḃḅḇ cçćĉċčḉ dďḋḍḏḑḓ eèéêëēĕėęěȅȇȩḕḗḙḛḝẹẻẽếềểễệ fḟ \
    gĝğġģǧǵḡ hĥȟḣḥḧḩḫẖ iìíîïĩīĭįǐȉȋḭḯỉị jĵǰ kķǩḱḳḵ lĺļľḷḹḻḽ mḿṁṃ nñńņňǹṅṇṉṋ \
    oòóôõöōŏőơǒǫǭȍȏȫȭȯȱṍṏṑṓọỏốồổỗộớờởỡợ pṕṗ rŕŗřȑȓṙṛṝṟ sśŝşšșṡṣṥṧṩ tţťțṫṭṯṱẗ \
    uùúûüũūŭůűųưǔǖǘǚǜȕȗṳṵṷṹṻụủứừửữự vṽṿ wŵẁẃẅẇẉẘ xẋẍ yýÿŷȳẏẙỳỵỷỹ zźżžẑẓẕ æǣǽ øǿ ſẛ ʒǯ αά εέ \
    ηή ιΐίϊ οό υΰϋύ ωώ σς аӑӓ гѓ еѐёӗ жӂӝ зӟ ийѝӣӥ кќ оӧ уўӯӱӳ чӵ ыӹ эӭ ії ѵѷ әӛ өӫ";

/// Up to `size` characters around `at`, in one line and without control characters, direction
/// marks or invisible characters.
fn excerpt(text: &str, at: usize, size: usize) -> String {
    let before = text[..at].char_indices().rev().take(size / 4).last();
    let start = before.map_or(at, |(start, _)| start);
    let end = text[start..].char_indices().nth(size);
    let end = end.map_or(text.len(), |(length, _)| start + length);
    let line = text[start..end].replace(|c: char| c.is_control() || is_unsafe_char(c), " ");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = |cut| if cut { "…" } else { "" };
    format!("{}{line}{}", cut(start > 0), cut(end < text.len()))
}

#[cfg(test)]
#[path = "../tests/unit/search.rs"]
mod tests;
