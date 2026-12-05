use super::*;

#[test]
fn stream_sizes_report_each_stored_row_in_order() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    let task = stream("task/t1");

    let sizes = log.stream_sizes(&task, 1, 10).unwrap();
    assert_eq!(sizes.len(), 3);
    assert!(sizes.iter().all(|size| *size > 16), "{sizes:?}");
    assert!(sizes[1] > sizes[0], "the row with the long text is larger");
    assert_eq!(sizes[0], sizes[2]);

    assert_eq!(log.stream_sizes(&task, 2, 1).unwrap(), vec![sizes[1]]);
    assert_eq!(log.stream_sizes(&task, 4, 10).unwrap(), Vec::<usize>::new());
}

#[test]
fn diagnostics_name_the_type_without_its_content() {
    let path = fixture();
    let mut log = open(&path);
    three(&mut log);
    assert_eq!(format!("{log:?}"), "EventLog { .. }");
    let stored = log.read_stream(&stream("task/t1"), 1, 1).unwrap();
    assert_eq!(
        format!("{:?}", stored[0]),
        "StoredEvent { position: 1, .. }"
    );
}

#[test]
fn the_busy_timeout_is_the_configured_one() {
    let path = fixture();
    let config = StorageConfig::from_toml_str("busy_timeout_ms = 123").unwrap();
    let log = EventLog::open_unanchored(&path, &config, keys("key-a", 1)).unwrap();
    assert_eq!(log.busy_timeout_ms(), 123);
}
