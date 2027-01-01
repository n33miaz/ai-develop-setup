//! `contracts/tools/rules.test.mjs` checks the same vectors, so both languages sign one text.

use ads_contracts::{CommandRequestV1, CommandWorkerClaimV1, CommandWorkerResultV1};
use ads_core::digest::sha256_text;
use ads_core::remote_command::{SigningTextError, signing_text};
use serde_json::{Value, json};

const CLAIM_TEXT: &str = concat!(
    "ads.remote-command/1\n",
    r#"{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAD","jsonrpc":"2.0","method":"worker.claim","params":{"#,
    r#""_meta":{"idempotency_key":"01ARZ3NDEKTSV4RRFFQ69G5FAE","origin":"remote","remote":{"#,
    r#""counter":1,"device_id":"device-worker","expires_at":"2030-01-02T03:05:05Z","#,
    r#""nonce":"AAAAAAAAAAAAAAAAAAAAAA=="}},"#,
    r#""queue_id":"queue-01","tools":["tool-a"],"workspace_aliases":["docs"]}}"#,
);

fn golden(path: &str) -> Value {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../contracts/golden/");
    let text = std::fs::read_to_string(format!("{root}{path}")).expect("golden file");
    serde_json::from_str(&text).expect("golden JSON")
}

fn claim() -> Value {
    golden("command.worker.claim.v1/valid/01-base.json")
}

/// A command whose parameters are open, so the text has to cope with anything JSON carries.
fn with_note(note: Value) -> Value {
    let mut command = claim();
    command["method"] = "session.write".into();
    command["params"]["note"] = note;
    command
}

/// Every path to a value that is not an object or a list.
fn leaves(value: &Value, path: String, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => map
            .iter()
            .for_each(|(key, item)| leaves(item, format!("{path}/{key}"), out)),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .for_each(|(at, item)| leaves(item, format!("{path}/{at}"), out)),
        _ => out.push(path),
    }
}

#[test]
fn claim_has_the_text_of_the_contract() {
    let typed: CommandWorkerClaimV1 = serde_json::from_value(claim()).unwrap();
    let open: CommandRequestV1 = serde_json::from_value(claim()).unwrap();

    assert_eq!(signing_text(&typed).unwrap(), CLAIM_TEXT);
    assert_eq!(signing_text(&open).unwrap(), CLAIM_TEXT);
    assert_eq!(signing_text(&claim()).unwrap(), CLAIM_TEXT);
}

#[test]
fn shared_vectors_have_the_digests_of_the_contract() {
    let result: CommandWorkerResultV1 =
        serde_json::from_value(golden("command.worker.result.v1/valid/01-base.json")).unwrap();
    let odd = with_note(json!({
        "\u{1f600}": "\"\\/\u{8}\u{c}\n\r\t\u{1}\u{7f}\u{2028}é",
        "\u{e000}": [-9_007_199_254_740_991_i64, 0, 9_007_199_254_740_991_u64],
        "B": null,
        "a": [true, false, {}, []],
    }));

    let digest = |text: Result<String, _>| sha256_text(text.unwrap().as_bytes());
    assert_eq!(
        digest(signing_text(&claim())),
        "sha256:42a7d49a0e6a25f6a99897423ec34346a697883b567bcae87e4c8adb17270939"
    );
    assert_eq!(
        digest(signing_text(&result)),
        "sha256:f75ce7804f86d398189e885e4d9be3846589cfce38f034a79d68f5a4aa0f7262"
    );
    assert_eq!(
        digest(signing_text(&odd)),
        "sha256:9e64ab612b4b45183d70cfa8f3182103dcea2f99a4f3d0c872e47a9185ea3823"
    );
}

#[test]
fn only_the_signature_is_left_out() {
    let base = claim();
    let text = signing_text(&base).unwrap();
    let mut paths = Vec::new();
    leaves(&base, String::new(), &mut paths);
    assert_eq!(paths.len(), 13);

    for path in paths {
        // The origin is refused rather than signed differently.
        if path == "/params/_meta/origin" {
            continue;
        }
        let mut changed = base.clone();
        *changed.pointer_mut(&path).unwrap() = "other".into();
        assert_eq!(
            signing_text(&changed).unwrap() == text,
            path == "/params/_meta/remote/signature",
            "{path}"
        );
    }
}

#[test]
fn a_signature_elsewhere_in_the_command_is_signed() {
    assert_ne!(
        signing_text(&with_note(json!({"signature": "a"}))),
        signing_text(&with_note(json!({"signature": "b"})))
    );
}

#[test]
fn text_cannot_pass_for_structure() {
    assert_ne!(
        signing_text(&with_note(json!(["a", "b"]))),
        signing_text(&with_note(json!(["a\",\"b"])))
    );
    assert_ne!(
        signing_text(&with_note(json!("1"))),
        signing_text(&with_note(json!(1)))
    );
}

#[test]
fn key_order_and_spacing_of_the_message_do_not_matter() {
    let message = r#"{ "params": { "workspace_aliases": ["docs"], "_meta": { "remote": {
        "nonce": "AAAAAAAAAAAAAAAAAAAAAA==", "expires_at": "2030-01-02T03:05:05Z", "counter": 1,
        "device_id": "device-worker" }, "origin": "remote",
        "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE" }, "tools": ["tool\u002da"],
        "queue_id": "queue-01" }, "method": "worker.claim", "jsonrpc": "2.0",
        "id": "01ARZ3NDEKTSV4RRFFQ69G5FAD" }"#;
    let message: Value = serde_json::from_str(message).unwrap();

    assert_eq!(signing_text(&message).unwrap(), CLAIM_TEXT);
}

#[test]
fn a_command_that_is_not_remote_has_no_text() {
    let mut local_with_block = claim();
    local_with_block["params"]["_meta"]["origin"] = "local".into();
    let mut no_block = claim();
    no_block["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove("remote");
    let mut null_block = claim();
    null_block["params"]["_meta"]["remote"] = Value::Null;
    let local = golden("command.request.v1/valid/01-base.json");

    for command in [
        local_with_block,
        no_block,
        null_block,
        local,
        json!([]),
        json!(null),
    ] {
        assert_eq!(signing_text(&command), Err(SigningTextError::NotRemote));
    }
}

#[test]
fn numbers_the_two_sides_could_write_differently_are_refused() {
    for number in [
        "1.5",
        "1.0",
        "1e3",
        "-0",
        "9007199254740992",
        "-9007199254740992",
        "18446744073709551615",
    ] {
        let note: Value = serde_json::from_str(number).unwrap();
        assert_eq!(
            signing_text(&with_note(json!([note]))),
            Err(SigningTextError::UnsupportedNumber),
            "{number}"
        );
    }
}
