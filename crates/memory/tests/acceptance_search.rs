//! Acceptance of the search filters. Everything is synthetic.

mod common;

use ads_core::memory_layers::SearchEngine;
use ads_memory::search::{Query, search};
use ads_memory::store::Filter;
use common::*;

#[test]
fn the_session_and_the_origin_filter_the_search_in_both_engines() {
    let mut store = open(&private_folder().join("memory.db"));
    let events = [("own", 1, false), ("imported", 2, true)].map(|(name, time_ms, imported)| {
        let mut event = record(name, time_ms, imported);
        event.session = name.into();
        event
    });
    store.write(&events).unwrap();
    let found = |engine, filter: Filter| {
        let mut limits = policy(&[]).search;
        (limits.engine, limits.time_limit_ms) = (engine, 60_000);
        let mut query = Query::new(SENTINEL);
        query.filter = filter;
        let found = search(&store, &limits, &query).unwrap();
        assert!(found.next.is_none());
        let sessions = found.sessions.into_iter().map(|hit| hit.session);
        sessions.collect::<Vec<_>>()
    };

    for engine in [SearchEngine::Scan, SearchEngine::Memory] {
        assert_eq!(found(engine, Filter::default()), ["imported", "own"]);
        for name in ["own", "imported"] {
            let filter = Filter {
                session: Some(name.into()),
                ..Filter::default()
            };
            assert_eq!(found(engine, filter), [name], "{engine:?}");
        }
        for (imported, name) in [(false, "own"), (true, "imported")] {
            let filter = Filter {
                imported: Some(imported),
                ..Filter::default()
            };
            assert_eq!(found(engine, filter), [name], "{engine:?}");
        }
    }
}
