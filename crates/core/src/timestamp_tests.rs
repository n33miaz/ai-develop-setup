use crate::timestamp::instant_key;

#[test]
fn malformed_text_has_no_instant() {
    for text in [
        "",
        "2030-01-02",
        "2030-01-02T03:04:05",
        "2030-01-02T03:04:05.Z",
        "2030-01-02T03:04:05.1234567Z",
        "2030-01-02T03:04:05.+5Z",
        "2030-01-02T03:04:05+00:00",
        "2030-01-02T03:04:0é",
    ] {
        assert_eq!(instant_key(text), None, "{text}");
    }
}

#[test]
fn the_fraction_counts_as_a_number() {
    assert!(instant_key("2030-01-02T03:04:05.5Z") > instant_key("2030-01-02T03:04:05Z"));
    assert_eq!(
        instant_key("2030-01-02T03:04:05Z"),
        instant_key("2030-01-02T03:04:05.000Z")
    );
}
