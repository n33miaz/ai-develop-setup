//! Time of a search in a store of 400,000 synthetic events. Ignored by default; to measure:
//! `cargo test --release -p ads-memory --test search_speed -- --ignored --nocapture`.
//! `ADS_MEMORY_SPEED_EVENTS` changes the number of events.

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy, SearchEngine};
use ads_memory::search::{Cursor, Found, Index, Query, search};
use ads_memory::store::{Filter, Record, Store};
use ads_private_dir::{ControlDir, Identity, create_dir};
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use std::{
    fs,
    io::ErrorKind,
    path::PathBuf,
    time::{Duration, Instant},
};

const EVENTS_PER_SESSION: u64 = 200;
/// The largest `search.time_limit_ms` that the policy accepts.
const LARGEST_LIMIT_MS: u32 = 60_000;
const WORDS: [&str; 16] = [
    "função", "server", "path", "código", "return", "teste", "error", "value", "então", "module",
    "arquivo", "build", "0x1f", "não", "string", "config",
];

struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(SecretKey::new(&[7; 32]))
    }
}

/// A fixed sequence, so every run has the same store.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

/// Half of the bodies up to 512 bytes, then fewer and larger ones up to the default cut.
fn body_size(numbers: &mut Numbers) -> usize {
    let (from, to) = match numbers.below(100) {
        0..50 => (32, 512),
        50..80 => (512, 2048),
        80..95 => (2048, 8192),
        _ => (8192, 16_384),
    };
    (from + numbers.below(to - from)) as usize
}

/// `common` is in one event of each session, and `oldest` only in the first event of all.
fn event(n: u64, numbers: &mut Numbers) -> Record {
    let size = body_size(numbers);
    let mut body = String::with_capacity(size + 32);
    if n == 0 {
        body += "oldest ";
    }
    if n.is_multiple_of(EVENTS_PER_SESSION) {
        body += "common ";
    }
    while body.len() < size {
        body += WORDS[numbers.below(16) as usize];
        // Identifiers and numbers make most of the different words of a real session.
        body += &format!(" v{} ", numbers.below(200_000));
    }
    Record {
        id: format!("event-{n:08}"),
        session: format!("session-{:06}", n / EVENTS_PER_SESSION),
        tool: "tool-a".into(),
        kind: CaptureEvent::Tool,
        time_ms: n as i64 * 1000,
        imported: false,
        folder: Some(format!("/work/project-{}", n / EVENTS_PER_SESSION % 20)),
        title: "synthetic title".into(),
        body,
    }
}

fn timed<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    println!("{what}: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
    result
}

/// Highest memory use of this process so far, where the system tells it.
fn print_memory(when: &str) {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status.lines().find(|line| line.starts_with("VmHWM"));
    println!("peak memory {when}: {}", peak.unwrap_or("unknown"));
}

/// Every page until the end, and where the last one that gave a session starts.
fn walk(mut query: Query, page: impl Fn(&Query) -> Found) -> (usize, usize, Option<Cursor>) {
    let (mut sessions, mut pages, mut last) = (0, 0, None);
    loop {
        let found = page(&query);
        pages += 1;
        if !found.sessions.is_empty() {
            last = query.after.take();
        }
        sessions += found.sessions.len();
        query.after = found.next;
        if query.after.is_none() {
            return (sessions, pages, last);
        }
    }
}

#[test]
#[ignore = "writes a store of about 1 GB and measures the time of a search"]
fn both_engines_on_a_large_store() {
    let events = std::env::var("ADS_MEMORY_SPEED_EVENTS");
    let events: u64 = events.map_or(400_000, |text| text.parse().unwrap());
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let identity = Identity::current().unwrap();
    let mut names = (0_u64..).map(|n| root.join(format!("speed-{}-{n}", std::process::id())));
    let is_new = |folder: &PathBuf| match create_dir(folder, &identity) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
        made => made.map(|()| true).unwrap(),
    };
    let folder = names.find(is_new).unwrap();
    let path = folder.join("memory.db");
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    let normalize = Box::new(move |folder: &str| policy.folder_name(folder));
    let home = ControlDir::open_user_owned(&folder, false).unwrap();
    let wait = Duration::from_secs(10);
    let mut store = Store::open(&path, &home, Box::new(Keys), normalize, wait).unwrap();
    let mut numbers = Numbers(0x9e37_79b9_7f4a_7c15);
    let mut bytes = 0;
    timed("write", || {
        for start in (0..events).step_by(2000) {
            let end = (start + 2000).min(events);
            let batch: Vec<_> = (start..end).map(|n| event(n, &mut numbers)).collect();
            bytes += batch.iter().map(|event| event.body.len()).sum::<usize>();
            store.write(&batch).unwrap();
        }
    });
    store.truncate_log().unwrap();
    let mib = |bytes: u64| bytes / (1024 * 1024);
    let size = mib(fs::metadata(&path).unwrap().len());
    println!(
        "events: {events}, bodies: {} MiB, file: {size} MiB",
        mib(bytes as u64)
    );

    let mut limits = MemoryLayersPolicy::from_toml(DEFAULT_POLICY)
        .unwrap()
        .search;
    println!("default: {limits:?}");
    limits.engine = SearchEngine::Scan;
    let page = |query: &Query| search(&store, &limits, query).unwrap();
    let common = Query::new("common");
    let first = timed("scan, first page", || page(&common));
    println!(
        "  sessions: {}, unfinished: {}",
        first.sessions.len(),
        first.next.is_some()
    );
    let rare = timed(
        "scan, default time limit, word only in the oldest event",
        || page(&Query::new("oldest")),
    );
    if let Some(next) = rare.next {
        let read = events - next.time_ms as u64 / 1000;
        println!("  events read before the limit: {read}");
    }
    let (sessions, pages, last) = timed("scan, every page", || walk(common.clone(), page));
    println!("  sessions: {sessions}, pages: {pages}");
    assert_eq!(sessions as u64, events.div_ceil(EVENTS_PER_SESSION));
    let mut last_page = common.clone();
    last_page.after = last;
    timed("scan, last page", || page(&last_page));
    print_memory("with scan");

    limits.time_limit_ms = LARGEST_LIMIT_MS;
    let whole = timed("scan, whole store within the largest time limit", || {
        search(&store, &limits, &Query::new("oldest")).unwrap()
    });
    println!(
        "  sessions: {}, unfinished: {}",
        whole.sessions.len(),
        whole.next.is_some()
    );

    let largest = Duration::from_millis(LARGEST_LIMIT_MS.into());
    let index = timed("memory, build within the largest time limit", || {
        Index::build(&store, &Filter::default(), None, largest).unwrap()
    });
    print_memory("with the index");
    let page = |query: &Query| index.find(&store, query, limits.limit).unwrap();
    timed("memory, first page after the build", || page(&common));
    timed("memory, last page after the build", || page(&last_page));
    let found = timed("memory, word only in the oldest event", || {
        page(&Query::new("oldest"))
    });
    println!(
        "  sessions: {}, unfinished: {}",
        found.sessions.len(),
        found.next.is_some()
    );
    drop(index);
    drop(store);
    // About 1 GB, in the folder this test created.
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(folder.join(format!("memory.db{suffix}")));
    }
    let _ = fs::remove_dir(folder);
}
