//! Searching the memory store with both engines. Everything is synthetic.

use ads_core::memory_layers::{
    CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy, Search, SearchEngine,
};
use ads_memory::search::{Cursor, Hit, Index, Query, search};
use ads_memory::store::{Filter, MemoryError, Record, Store};
use ads_private_dir::ControlDir;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const SENTINEL: &str = "heronsentinelword";
const ENGINES: [SearchEngine; 2] = [SearchEngine::Scan, SearchEngine::Memory];

struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[7; 32]))
    }
}

fn database() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let folder = root.join(format!("search-{}-{stamp}-{next}", std::process::id()));
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder.join("memory.db")
}

fn open(path: &Path) -> Store {
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    let normalize = Box::new(move |folder: &str| policy.folder_name(folder));
    let home = ControlDir::open_user_owned(path.parent().unwrap(), false).unwrap();
    let wait = Duration::from_secs(10);
    Store::open(path, &home, Box::new(Keys), normalize, wait).unwrap()
}

fn store(records: &[Record]) -> Store {
    let mut store = open(&database());
    store.write(records).unwrap();
    store
}

fn record(id: &str, session: &str, time_ms: i64, body: &str) -> Record {
    Record {
        id: id.into(),
        session: session.into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms,
        imported: false,
        folder: Some("/work/egret".into()),
        title: "plain title".into(),
        body: body.into(),
    }
}

fn limits(engine: SearchEngine, time_limit_ms: u32, limit: u32) -> Search {
    Search {
        engine,
        time_limit_ms,
        limit,
    }
}

/// Every page until the end.
fn pages(store: &Store, limits: &Search, mut query: Query) -> Vec<Vec<Hit>> {
    let mut pages = Vec::new();
    loop {
        let found = search(store, limits, &query).unwrap();
        pages.push(found.sessions);
        assert!(pages.len() < 1000, "the search does not advance");
        match found.next {
            Some(next) => query.after = Some(next),
            None => return pages,
        }
    }
}

fn sessions(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|hit| hit.session.as_str()).collect()
}

/// The sessions of a complete search, the same with both engines.
fn find(store: &Store, query: &Query) -> Vec<String> {
    let [scan, memory] = ENGINES.map(|engine| {
        let found = search(store, &limits(engine, 60_000, 500), query).unwrap();
        assert!(found.next.is_none());
        found.sessions
    });
    assert_eq!(scan, memory);
    sessions(&scan).into_iter().map(str::to_owned).collect()
}

#[test]
fn accents_and_case_do_not_matter() {
    let store = store(&[
        record("e1", "composed", 5, "Decisão: AÇÃO do Pingüim"),
        // The same words with combining marks.
        record(
            "e2",
            "combining",
            4,
            "decisa\u{303}o ac\u{327}a\u{303}o pingu\u{308}im",
        ),
        record("e3", "bare", 3, "DECISAO,acao;pinguim"),
        record("e4", "partial", 2, "decisão pinguim"),
        record("e5", "longer-word", 1, "decisões açãozinha pinguins"),
    ]);
    for text in [
        "decisao acao pinguim",
        "PINGÜIM  Ação DECISÃO",
        "ac\u{327}a\u{303}o pinguim decisao",
        "ação-ação/pinguim (decisão)",
    ] {
        assert_eq!(
            find(&store, &Query::new(text)),
            ["composed", "combining", "bare"],
            "{text}"
        );
    }
}

#[test]
fn letters_of_other_scripts_match_in_both_engines() {
    let store = store(&[
        record("e1", "greek", 3, "Ελλάδα \u{1f980} 数据"),
        record("e2", "cyrillic", 2, "Ёлка İstanbul"),
        record("e3", "symbols", 1, "a_b\0c\"d* NOT e"),
    ]);
    for (text, expected) in [
        ("ελλαδα", "greek"),
        ("数据", "greek"),
        ("елка istanbul", "cyrillic"),
        ("a b c d not", "symbols"),
        ("\"d*\"", "symbols"),
    ] {
        assert_eq!(find(&store, &Query::new(text)), [expected], "{text}");
    }
}

#[test]
fn a_text_without_words_is_refused() {
    let store = store(&[record("e1", "s1", 1, "text")]);
    for engine in ENGINES {
        for text in ["", " \t", "--- !"] {
            let found = search(&store, &limits(engine, 1000, 5), &Query::new(text));
            assert_eq!(found.err(), Some(MemoryError::InvalidField("text")));
        }
    }
}

#[test]
fn a_limit_of_zero_is_refused() {
    let store = store(&[record("e1", "s1", 1, "text")]);
    let refused = Some(MemoryError::InvalidField("limit"));
    let query = Query::new("text");
    for engine in ENGINES {
        let found = search(&store, &limits(engine, 1000, 0), &query);
        assert_eq!(found.err(), refused, "{engine:?}");
    }
}

#[test]
fn the_index_refuses_a_limit_of_zero() {
    let store = store(&[record("e1", "s1", 1, "text")]);
    let query = Query::new("text");
    let index = Index::build(&store, &query.filter, None, Duration::from_secs(60)).unwrap();
    let refused = Some(MemoryError::InvalidField("limit"));
    assert_eq!(index.find(&store, &query, 0).err(), refused);
}

#[test]
fn a_session_appears_once_with_its_newest_matching_event() {
    let mut newest = record("e3", "s1", 30, "nothing here");
    newest.tool = "tool-b".into();
    let store = store(&[
        record("e1", "s1", 10, "heron"),
        record("e2", "s1", 20, "the\u{1b}\u{7}heron\n\n returned"),
        newest,
        record("e4", "s2", 15, "heron"),
        // Both words are in the session, but in no single event.
        record("e5", "s3", 16, "returned"),
        record("e6", "s3", 17, "heron"),
    ]);
    for engine in ENGINES {
        let query = Query::new("heron returned");
        let found = search(&store, &limits(engine, 60_000, 5), &query).unwrap();
        let expected = Hit {
            session: "s1".into(),
            time_ms: 20,
            tool: "tool-a".into(),
            folder: Some("/work/egret".into()),
            excerpt: "plain title the heron returned".into(),
        };
        assert_eq!(found.sessions, [expected]);
    }
    assert_eq!(find(&store, &Query::new("heron")), ["s1", "s3", "s2"]);
}

#[test]
fn the_excerpt_is_short_and_shows_the_word() {
    let body = format!("{} Ação {}", "ç ".repeat(5000), "ã ".repeat(5000));
    let store = store(&[record("e1", "s1", 1, &body)]);
    for (size, longest) in [(40, 42), (1, 3), (0, 2)] {
        let mut query = Query::new("acao");
        query.excerpt_chars = size;
        for engine in ENGINES {
            let found = search(&store, &limits(engine, 60_000, 5), &query).unwrap();
            let excerpt = &found.sessions[0].excerpt;
            assert!(excerpt.chars().count() <= longest, "{excerpt}");
            assert!(size < 40 || excerpt.contains("Ação"), "{excerpt}");
        }
    }
}

#[test]
fn filters_are_applied_before_the_words() {
    let mut events =
        [1, 2, 3, 4, 5].map(|n| record(&format!("e{n}"), &format!("s{n}"), n, "heron"));
    events[0].folder = Some("/work/heron".into());
    events[1].tool = "tool-b".into();
    events[2].kind = CaptureEvent::Failure;
    let store = store(&events);
    let with = |change: &dyn Fn(&mut Filter)| {
        let mut query = Query::new("heron");
        change(&mut query.filter);
        find(&store, &query)
    };
    assert_eq!(
        with(&|f| f.project = store.project_key("/work/heron")),
        ["s1"]
    );
    assert_eq!(with(&|f| f.tool = Some("tool-b".into())), ["s2"]);
    assert_eq!(with(&|f| f.kind = Some(CaptureEvent::Failure)), ["s3"]);
    let period = with(&|f| (f.from_ms, f.until_ms) = (Some(3), Some(5)));
    assert_eq!(period, ["s4", "s3"]);
}

/// 600 events of 90 sessions, mixed in time, many of them in the same millisecond.
fn many() -> Vec<Record> {
    let body = |n: i64| {
        if n % 3 == 0 {
            "Garça azul"
        } else {
            "outra coisa"
        }
    };
    let event = |n: i64| {
        record(
            &format!("e{n}"),
            &format!("s{}", n * 7 % 90),
            n / 4,
            body(n),
        )
    };
    (0..600).map(event).collect()
}

#[test]
fn a_reached_time_limit_is_unfinished_and_continuing_repeats_nothing() {
    let store = store(&many());
    let whole = find(&store, &Query::new("garca"));
    assert_eq!(whole.len(), 30);
    for engine in ENGINES {
        let query = Query::new("garca");
        let first = search(&store, &limits(engine, 0, 500), &query).unwrap();
        assert!(first.next.is_some(), "{engine:?}");
        assert!(first.sessions.len() < whole.len(), "{engine:?}");
        let pages = pages(&store, &limits(engine, 0, 500), query).concat();
        assert_eq!(sessions(&pages), whole, "{engine:?}");
    }
}

#[test]
fn pages_by_limit_agree_and_repeat_nothing() {
    let store = store(&many());
    let whole = find(&store, &Query::new("garca"));
    for limit in [1, 7, 30] {
        let [scan, memory] = ENGINES
            .map(|engine| pages(&store, &limits(engine, 60_000, limit), Query::new("garca")));
        assert_eq!(scan, memory);
        assert!(scan.iter().all(|page| page.len() <= limit as usize));
        assert_eq!(sessions(&scan.concat()), whole);
        assert_eq!(
            scan.concat()
                .iter()
                .map(|hit| &hit.session)
                .collect::<HashSet<_>>()
                .len(),
            30
        );
    }
}

#[test]
fn the_place_to_continue_survives_being_written_down() {
    let store = store(&many());
    let limits = limits(SearchEngine::Scan, 60_000, 5);
    let mut query = Query::new("garca");
    let next = search(&store, &limits, &query).unwrap().next.unwrap();
    let written = serde_json::to_string(&next).unwrap();
    query.after = Some(next);
    let expected = search(&store, &limits, &query).unwrap().sessions;
    query.after = Some(serde_json::from_str::<Cursor>(&written).unwrap());
    assert_eq!(search(&store, &limits, &query).unwrap().sessions, expected);
}

#[test]
fn one_index_answers_many_questions() {
    let store = store(&many());
    let filter = Filter::default();
    let index = Index::build(&store, &filter, None, Duration::from_secs(60)).unwrap();
    for text in ["garca", "azul GARÇA", "coisa", "absent"] {
        let mut query = Query::new(text);
        let whole = find(&store, &query);
        let mut found = Vec::new();
        loop {
            let page = index.find(&store, &query, 4).unwrap();
            found.extend(page.sessions);
            let Some(next) = page.next else { break };
            query.after = Some(next);
        }
        assert_eq!(sessions(&found), whole, "{text}");
        assert_eq!(whole.is_empty(), text == "absent");
    }
}

/// Asks an index for pages until it ends, and checks that every step goes to an older place.
/// Gives whether older events are left, which need the next index.
fn pages_of_index(store: &Store, index: &Index, query: &mut Query, found: &mut Vec<Hit>) -> bool {
    for _ in 0..1000 {
        let page = index.find(store, query, 4).unwrap();
        found.extend(page.sessions);
        let Some(next) = page.next else {
            return page.index_ended;
        };
        if let Some(after) = &query.after {
            assert!(place(&next) < place(after), "the search goes back");
        }
        query.after = Some(next);
    }
    panic!("the search does not advance");
}

/// Time and id of a cursor, read from its written form.
fn place(cursor: &Cursor) -> (i64, String) {
    let written = serde_json::to_value(cursor).unwrap();
    (cursor.time_ms, written["id"].as_str().unwrap().to_owned())
}

#[test]
fn pages_over_a_partial_index_end_and_the_next_index_continues() {
    let store = store(&many());
    let filter = Filter::default();
    for text in ["garca", "azul GARÇA", "coisa", "absent"] {
        let mut query = Query::new(text);
        let whole = find(&store, &query);

        // Only the pages of one index: they end, and say that events are left.
        let index = Index::build(&store, &filter, None, Duration::ZERO).unwrap();
        let mut found = Vec::new();
        assert!(pages_of_index(&store, &index, &mut query, &mut found));
        assert_eq!(sessions(&found), whole[..found.len()], "{text}");

        // The loop of the documentation.
        let (mut query, mut found, mut indexes) = (Query::new(text), Vec::new(), 1);
        let mut index = index;
        loop {
            let page = index.find(&store, &query, 4).unwrap();
            found.extend(page.sessions);
            let last = page.next.is_none();
            query.after = page.next.or(query.after);
            if page.index_ended {
                index =
                    Index::build(&store, &filter, query.after.as_ref(), Duration::ZERO).unwrap();
                indexes += 1;
                assert!(indexes < 100, "the search does not advance");
            } else if last {
                break;
            }
        }
        assert!(indexes > 2);
        assert_eq!(sessions(&found), whole, "{text}");
    }
}

#[test]
fn a_cursor_at_or_past_the_end_of_the_index_never_goes_back() {
    let store = store(&many());
    let index = Index::build(&store, &Filter::default(), None, Duration::ZERO).unwrap();
    // The word is in no event, so each page of a scan without time ends after one batch.
    let mut query = Query::new("absent");
    for _ in 0..3 {
        let limits = limits(SearchEngine::Scan, 0, 5);
        let scanned = search(&store, &limits, &query).unwrap();
        assert!(!scanned.index_ended);
        query.after = scanned.next;
        let mut other = Query::new("garca");
        other.after = query.after.clone();
        let found = index.find(&store, &other, 5).unwrap();
        assert!(found.sessions.is_empty());
        assert!(found.next.is_none());
        assert!(found.index_ended);
    }
}

#[test]
fn a_search_that_builds_its_own_index_never_asks_for_another() {
    let store = store(&many());
    for engine in ENGINES {
        for time_limit_ms in [0, 60_000] {
            let limits = limits(engine, time_limit_ms, 5);
            let found = search(&store, &limits, &Query::new("absent")).unwrap();
            assert_eq!(found.next.is_some(), time_limit_ms == 0);
            assert!(!found.index_ended);
        }
    }
}

#[test]
fn very_long_words_that_differ_at_the_end_are_different() {
    let long = "a".repeat(40_000);
    let store = store(&[
        record("e1", "same-start", 2, &format!("{long}b")),
        record("e2", "exact", 1, &format!("{long}c")),
    ]);
    assert_eq!(find(&store, &Query::new(&format!("{long}c"))), ["exact"]);
    assert!(find(&store, &Query::new(&format!("{long}d"))).is_empty());
}

#[test]
fn the_final_sigma_is_a_sigma() {
    let store = store(&[
        record("e1", "final", 3, "οδος"),
        record("e2", "capital", 2, "ΟΔΟΣ"),
        record("e3", "accent", 1, "οδός"),
    ]);
    for text in ["ΟΔΟΣ", "οδος", "οδοσ", "Οδός"] {
        let found = find(&store, &Query::new(text));
        assert_eq!(found, ["final", "capital", "accent"], "{text}");
    }
}

#[test]
fn the_excerpt_has_no_direction_marks_or_invisible_characters() {
    let body = "marker \u{202e}evil\u{2066} \u{200b}x\u{feff}\u{2028}y\u{ad} \u{e0041}end";
    let store = store(&[record("e1", "s1", 1, body)]);
    for engine in ENGINES {
        let found = search(&store, &limits(engine, 60_000, 5), &Query::new("marker")).unwrap();
        assert_eq!(found.sessions[0].excerpt, "plain title marker evil x y end");
    }
}

#[test]
fn an_event_deleted_after_the_index_was_built_is_not_shown() {
    use ads_memory::delete::Selection;
    let mut store = store(&[
        record("e1", "s1", 1, "heron"),
        record("e2", "s2", 2, "egret"),
        record("e3", "s3", 3, "heron"),
    ]);
    let index = Index::build(&store, &Filter::default(), None, Duration::from_secs(60)).unwrap();
    let gone = Selection::Session("s3".into());
    let code = store.preview(&gone).unwrap().code;
    store.delete(&gone, &code, 9).unwrap();
    let found = index.find(&store, &Query::new("heron"), 5).unwrap();
    assert_eq!(sessions(&found.sessions), ["s1"]);
}

#[test]
fn the_memory_engine_leaves_no_text_on_disk() {
    let path = database();
    let mut store = open(&path);
    let event = |n: i64| {
        record(
            &format!("e{n}"),
            "s1",
            n,
            &format!("{SENTINEL} ").repeat(200),
        )
    };
    store
        .write(&(0..300).map(event).collect::<Vec<_>>())
        .unwrap();
    let limits = limits(SearchEngine::Memory, 60_000, 5);
    let index = Index::build(&store, &Filter::default(), None, Duration::from_secs(60)).unwrap();
    let found = search(&store, &limits, &Query::new(SENTINEL)).unwrap();
    assert_eq!(found.sessions.len(), 1);
    let clean = |when: &str| {
        let files: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert!(!files.is_empty());
        for file in files {
            let file = file.unwrap();
            assert!(file.file_name().to_string_lossy().starts_with("memory.db"));
            let bytes = fs::read(file.path()).unwrap();
            let needle = SENTINEL.as_bytes();
            assert!(
                !bytes.windows(needle.len()).any(|part| part == needle),
                "{when}"
            );
        }
    };
    clean("with the index in memory");
    drop(index);
    drop(store);
    clean("after closing");
}

#[test]
fn debug_output_carries_no_content() {
    let store = store(&[record("e1", SENTINEL, 1, SENTINEL)]);
    let query = Query::new(SENTINEL);
    let found = search(&store, &limits(SearchEngine::Scan, 1000, 1), &query).unwrap();
    assert!(found.next.is_some());
    assert!(!format!("{query:?} {found:?}").contains(SENTINEL));
}
