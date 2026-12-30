use ads_adapter_collectors::context::context_usage;

fn usage(input: &str) -> Option<(u64, u64)> {
    context_usage(input.as_bytes()).map(|usage| (usage.used, usage.capacity.get()))
}

#[test]
fn measures_every_known_status_shape() {
    for (input, expected) in [
        (
            r#"{"context_window":{"context_window_size":200000,"current_usage":1000}}"#,
            (1000, 200_000),
        ),
        (
            r#"{"context_window":{"context_window_size":200000,"current_usage":{"input_tokens":1,
                "cache_creation_input_tokens":20,"cache_read_input_tokens":300,"output_tokens":4000}}}"#,
            (321, 200_000),
        ),
        (
            r#"{"context_window":{"context_window_size":200000,"used_percentage":80}}"#,
            (160_000, 200_000),
        ),
        (
            "\u{feff}{\"context_window\":{\"context_window_size\":10,\"current_usage\":12}}",
            (12, 10),
        ),
    ] {
        assert_eq!(usage(input), Some(expected), "{input}");
    }
}

#[test]
fn a_status_without_both_numbers_is_not_a_measurement() {
    for input in [
        "",
        "not json",
        "{}",
        r#"{"context_window":{"current_usage":1000}}"#,
        r#"{"context_window":{"context_window_size":200000}}"#,
        r#"{"context_window":{"context_window_size":0,"current_usage":1000}}"#,
        r#"{"context_window":{"context_window_size":-1,"current_usage":1000}}"#,
        r#"{"context_window":{"context_window_size":200000,"current_usage":{"input_tokens":"1"}}}"#,
    ] {
        assert_eq!(usage(input), None, "{input}");
    }
}
