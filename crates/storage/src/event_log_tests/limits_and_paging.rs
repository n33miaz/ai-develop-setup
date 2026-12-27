use super::*;

#[test]
fn oversized_event_is_refused_without_writing_and_reads_are_paged() {
    let path = fixture();
    let config = StorageConfig::from_toml_str("max_event_bytes = 64\nread_page_limit = 2").unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    let big = event(
        "task/t1",
        1,
        1,
        serde_json::json!({ "text": "x".repeat(64) }),
    );
    assert_eq!(log.append(&big).unwrap_err(), StorageError::TooLarge);
    assert_eq!(log.head(&stream("task/t1")), Ok(0));
    for n in 1..=5 {
        log.append(&event("task/t1", n, n, serde_json::json!({ "n": n })))
            .unwrap();
    }
    let seqs = |from| -> Vec<u64> {
        log.read_stream(&stream("task/t1"), from, 100)
            .unwrap()
            .iter()
            .map(|s| s.event.seq.get())
            .collect()
    };
    assert_eq!(seqs(1), [1, 2]);
    assert_eq!(seqs(3), [3, 4]);
    assert_eq!(seqs(5), [5]);
    assert_eq!(seqs(6), Vec::<u64>::new());
}

#[test]
fn type_and_stream_family_are_bounded() {
    let path = fixture();
    let mut log = open(&path);
    let kind = |n: usize| format!("urn:ads:event:task.{}:1", "a".repeat(n));
    // "urn:ads:event:task." is 19 bytes and ":1" two: 107 letters reach 128.
    let at_limit = gate_event(&kind(107), "task/t1", 1, 1, serde_json::json!({}));
    assert_eq!(at_limit.r#type.as_str().len(), 128);
    log.append(&at_limit).unwrap();
    assert_eq!(
        log.append(&gate_event(
            &kind(108),
            "task/t1",
            2,
            2,
            serde_json::json!({})
        ))
        .unwrap_err(),
        StorageError::InvalidEvent
    );
    let family = |n: usize| format!("{}/x", "f".repeat(n));
    log.append(&event(&family(32), 1, 3, serde_json::json!({})))
        .unwrap();
    assert_eq!(
        log.append(&event(&family(33), 1, 4, serde_json::json!({})))
            .unwrap_err(),
        StorageError::InvalidEvent
    );
    assert_eq!(log.verify_chain(), Ok(2));
}

#[test]
fn event_size_limit_is_inclusive_and_empty_reads_are_empty() {
    let path = fixture();
    let config = StorageConfig::from_toml_str("max_event_bytes = 64").unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    // The JSON around the text, {"t":""}, takes 8 bytes.
    let sized = |n: usize, seq| {
        event(
            "task/t1",
            seq,
            seq,
            serde_json::json!({ "t": "x".repeat(n) }),
        )
    };
    log.append(&sized(56, 1)).unwrap();
    assert_eq!(
        log.append(&sized(57, 2)).unwrap_err(),
        StorageError::TooLarge
    );
    assert_eq!(log.head(&stream("task/t1")), Ok(1));
    assert!(
        log.read_stream(&stream("task/t1"), 1, 0)
            .unwrap()
            .is_empty()
    );
    assert!(
        log.read_stream(&stream("task/none"), 1, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        log.read_stream(&stream("task/t1"), 2, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn page_stops_at_the_byte_budget_and_always_makes_progress() {
    let path = fixture();
    let config =
        StorageConfig::from_toml_str("max_event_bytes = 64\nread_page_max_bytes = 150").unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    // 50 bytes of JSON each, 66 of ciphertext: two fit in 150, three do not.
    for n in 1..=5 {
        log.append(&event(
            "task/t1",
            n,
            n,
            serde_json::json!({ "t": "y".repeat(42) }),
        ))
        .unwrap();
    }
    let seqs = |log: &EventLog, from| -> Vec<u64> {
        log.read_stream(&stream("task/t1"), from, 100)
            .unwrap()
            .iter()
            .map(|s| s.event.seq.get())
            .collect()
    };
    assert_eq!(seqs(&log, 1), [1, 2]);
    assert_eq!(seqs(&log, 3), [3, 4]);
    assert_eq!(seqs(&log, 5), [5]);
    drop(log);
    // A budget smaller than one row still returns that row alone.
    let tight =
        StorageConfig::from_toml_str("max_event_bytes = 64\nread_page_max_bytes = 64").unwrap();
    let log = EventLog::open_unanchored(&path, &tight, keys("key-a", 1)).unwrap();
    assert_eq!(seqs(&log, 1), [1]);
    assert_eq!(seqs(&log, 2), [2]);
}

#[test]
fn reading_numeric_arrays_measures_retained_event_memory() {
    use serde_json::Value;

    let path = fixture();
    let config =
        StorageConfig::from_toml_str("max_event_bytes = 20000\nread_page_max_bytes = 40000")
            .unwrap();
    let mut log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    for n in 1..=3 {
        log.append(&event(
            "task/t1",
            n,
            n,
            serde_json::json!({ "numbers": vec![0; 8192] }),
        ))
        .unwrap();
    }
    let page = log.read_stream(&stream("task/t1"), 1, 10).unwrap();
    assert_eq!(page.len(), 2);
    let row_bytes: u32 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT length(data_ct) FROM event WHERE position = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let page_slots = page.capacity() * std::mem::size_of::<crate::StoredEvent>();
    let mut array_bytes = 0;
    for event in &page {
        let Value::Array(numbers) = &event.event.data["numbers"] else {
            panic!("expected numeric array");
        };
        assert_eq!(numbers.len(), 8192);
        array_bytes += numbers.capacity() * std::mem::size_of::<Value>();
    }
    eprintln!(
        "ciphertext per event: {row_bytes} B; retained per event: {} B of array slots; page: {} B of array and event slots",
        array_bytes / page.len(),
        array_bytes + page_slots,
    );
}

#[test]
fn read_stream_refuses_a_missing_seq_inside_the_page() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    log.append(&event("task/t1", 4, 4, serde_json::json!({})))
        .unwrap();
    drop(log);
    tamper(&path, "DELETE FROM event WHERE position = 2", None);
    let log = open(&path);
    assert_eq!(
        log.read_stream(&stream("task/t1"), 1, 10).unwrap_err(),
        StorageError::ChainBroken { position: 3 }
    );
    // Starting at the missing seq is refused too.
    assert_eq!(
        log.read_stream(&stream("task/t1"), 2, 10).unwrap_err(),
        StorageError::ChainBroken { position: 3 }
    );
    // After the gap the rows still read.
    assert_eq!(log.read_stream(&stream("task/t1"), 3, 10).unwrap().len(), 2);
}
