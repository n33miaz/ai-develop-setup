//! Every line of a corpus is one input and all that the lexer reads from it. Both dialects read the
//! same inputs, so a change that reaches the other dialect shows up in its file.

use serde_json::{Value, json};

use super::{Dialect, parse};

const POSIX: &str = include_str!("corpus/posix.jsonl");
const POWERSHELL: &str = include_str!("corpus/powershell.jsonl");
const DEPTH: u32 = 3;

fn cases(corpus: &str) -> Vec<Value> {
    let case = |line| serde_json::from_str(line).expect("a corpus line is a JSON object");
    corpus.lines().map(case).collect()
}

fn input(case: &Value) -> &str {
    case["input"].as_str().expect("a corpus line has an input")
}

fn read(input: &str, dialect: Dialect) -> Value {
    let script = parse(input, dialect, DEPTH);
    let fed: Vec<_> = script.fed.iter().map(|r| [r.start, r.end]).collect();
    json!({
        "input": input,
        "commands": script.commands,
        "bodies": script.bodies,
        "fed": fed,
        "expands": script.expands,
        "loose": script.loose,
        "incomplete": script.incomplete,
    })
}

fn assert_corpus(corpus: &str, dialect: Dialect) {
    let changed: Vec<String> = cases(corpus)
        .iter()
        .map(|expected| (expected, read(input(expected), dialect)))
        .filter(|(expected, actual)| *expected != actual)
        .map(|(expected, actual)| format!("- {expected}\n+ {actual}"))
        .collect();
    assert!(
        changed.is_empty(),
        "{dialect:?} reads {} inputs differently:\n{}",
        changed.len(),
        changed.join("\n")
    );
}

#[test]
fn posix_reads_its_corpus() {
    assert_corpus(POSIX, Dialect::Posix);
}

#[test]
fn powershell_reads_its_corpus() {
    assert_corpus(POWERSHELL, Dialect::Powershell);
}

#[test]
fn both_dialects_read_the_same_inputs() {
    let (posix, powershell) = (cases(POSIX), cases(POWERSHELL));
    assert!(!posix.is_empty());
    let inputs = |cases: &[Value]| -> Vec<String> {
        cases.iter().map(|case| input(case).to_owned()).collect()
    };
    assert_eq!(inputs(&posix), inputs(&powershell));
}
