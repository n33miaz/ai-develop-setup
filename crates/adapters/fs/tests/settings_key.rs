//! One key of an agent settings file, written and taken back on real temporary folders.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use ads_adapter_fs::compaction::{AgentSettings, Change, Error, Plan, Receipt};
use ads_adapter_fs::instructions::{Error as FileError, Settings};
use ads_core::gate::{AbsPath, Decision};
use ads_core::settings_key::{KeyError, add_key, remove_key};
use ads_core::settings_key_toml;
use common::Sandbox;

const DAY: &str = "2027-01-01";
const KEY: &[&str] = &["statusLine"];
const VALUE: &str = r#"{"type":"command","command":"ads-status-line --role interactive"}"#;
const MEMBER: &str =
    r#""statusLine": {"type":"command","command":"ads-status-line --role interactive"},"#;
/// Uneven spacing, mixed line ends and text outside ASCII: all of it has to survive.
const MINE: &str = "\u{feff}{\r\n  \"theme\": \"célula\",\n\t\"env\" : {\"KEEP\":\"1\"}\r\n}";

fn adapter() -> AgentSettings {
    AgentSettings::new(Settings::defaults(), Vec::new()).unwrap()
}

fn settings(sandbox: &Sandbox, text: &str) -> PathBuf {
    let file = sandbox.dir("session").join("settings.json");
    fs::write(&file, text).unwrap();
    file
}

fn plan_add(file: &Path) -> Result<Plan, Error> {
    adapter().plan_key(file, |text| add_key(text, KEY, VALUE))
}

fn plan_remove(file: &Path) -> Result<Plan, Error> {
    adapter().plan_key(file, |text| remove_key(text, KEY, VALUE))
}

fn apply(plan: &Plan) -> Receipt {
    let applied = adapter().apply(plan, DAY, |_| Decision::Allowed);
    applied.unwrap().unwrap()
}

fn read(file: &Path) -> String {
    fs::read_to_string(file).unwrap()
}

fn assert_untouched(file: &Path, text: &str) {
    assert_eq!(read(file), text);
    let entries = fs::read_dir(file.parent().unwrap()).unwrap();
    assert_eq!(entries.count(), 1, "no copy was made");
}

#[test]
fn the_dry_run_shows_only_the_key_and_writes_nothing() {
    let sandbox = Sandbox::new("key-plan");
    for text in [MINE, "{\"theme\": \"x\"}", "{\"static\": 1}"] {
        let file = settings(&sandbox, text);

        let plan = plan_add(&file).unwrap();

        assert_eq!(plan.change(), Change::Enable);
        assert_eq!((plan.added(), plan.removed()), (MEMBER, ""), "{text}");
        assert!(!plan.reformats());
        assert!(!format!("{plan:?}").contains("KEEP"));
        assert_untouched(&file, text);
    }
}

#[test]
fn writing_copies_the_file_first_and_keeps_every_other_byte() {
    let sandbox = Sandbox::new("key-write");
    let file = settings(&sandbox, MINE);

    let receipt = apply(&plan_add(&file).unwrap());

    assert_eq!(
        receipt.backup,
        file.with_file_name("settings.json.antes-2027-01-01")
    );
    assert_eq!(read(&receipt.backup), MINE);
    let written = read(&file);
    assert_eq!(written.replacen(&format!("\r\n  {MEMBER}"), "", 1), MINE);

    let again = plan_add(&file).unwrap();
    assert_eq!(again.change(), Change::Unchanged);
    let applied = adapter().apply(&again, DAY, |_| panic!("nothing to confirm"));
    assert_eq!(applied.unwrap(), None);
}

#[test]
fn undo_takes_only_the_key_out_and_keeps_later_edits() {
    let sandbox = Sandbox::new("key-undo");
    let file = settings(&sandbox, MINE);
    let receipt = apply(&plan_add(&file).unwrap());
    fs::write(&file, read(&file).replace("célula", "later")).unwrap();
    assert!(
        matches!(
            adapter().plan_undo(&receipt),
            Err(Error::File(FileError::Changed))
        ),
        "the whole copy would drop the later edit"
    );

    let plan = plan_remove(&file).unwrap();
    assert_eq!(plan.change(), Change::Undo);
    assert_eq!((plan.added(), plan.removed()), ("", MEMBER));
    let undone = apply(&plan);

    assert!(undone.undo);
    assert_eq!(read(&file), MINE.replace("célula", "later"));
    assert_eq!(plan_remove(&file).unwrap().change(), Change::Unchanged);
}

#[test]
fn a_value_set_by_something_else_is_refused_both_ways() {
    let sandbox = Sandbox::new("key-foreign");
    let text = r#"{"statusLine": {"type": "command", "command": "mine.sh"}}"#;
    let file = settings(&sandbox, text);
    for result in [plan_add(&file), plan_remove(&file)] {
        assert!(
            matches!(result, Err(Error::Key(KeyError::ForeignValue))),
            "{result:?}"
        );
    }
    assert_untouched(&file, text);
}

#[test]
fn without_confirmation_or_after_a_change_nothing_is_written() {
    let sandbox = Sandbox::new("key-denied");
    let file = settings(&sandbox, MINE);
    let plan = plan_add(&file).unwrap();
    for answer in [Decision::RequiresApproval, Decision::Denied] {
        let result = adapter().apply(&plan, DAY, |_| answer);
        assert!(matches!(result, Err(Error::File(FileError::NotAuthorized))));
        assert_untouched(&file, MINE);
    }
    fs::write(&file, "{}").unwrap();
    let result = adapter().apply(&plan, DAY, |_| panic!("not asked"));
    assert!(matches!(result, Err(Error::File(FileError::Changed))));
    assert_untouched(&file, "{}");
}

#[test]
fn an_edit_that_reaches_other_text_is_refused() {
    let sandbox = Sandbox::new("key-wide");
    let text = "{\"a\": 1, \"b\": 2}";
    let file = settings(&sandbox, text);
    for other in [
        "{\"a\": 9, \"b\": 2}",
        "{\"new\": 0, \"a\": 1, \"b\": 2, \"c\": 3}",
        "{}\n",
    ] {
        let result = adapter().plan_key(&file, |_| Ok(Some(other.to_owned())));
        assert!(
            matches!(result, Err(Error::NotOneStretch)),
            "{other}: {result:?}"
        );
    }
    assert_untouched(&file, text);
}

#[test]
fn login_files_and_tool_and_account_folders_are_refused_before_reading() {
    let sandbox = Sandbox::new("key-folders");
    let account = sandbox.dir("account");
    let listed = AbsPath::parse(account.to_str().unwrap()).unwrap();
    let adapter = AgentSettings::new(Settings::defaults(), vec![listed]).unwrap();
    let plan = |file: PathBuf| adapter.plan_key(&file, |_| panic!("the file was read"));
    for folder in [".claude", ".codex", ".copilot", ".gemini", ".qwen"] {
        let result = plan(sandbox.file(&format!("{folder}/settings.json"), MINE));
        assert!(
            matches!(result, Err(Error::ToolFolder)),
            "{folder}: {result:?}"
        );
    }
    let result = plan(sandbox.file("account/settings.json", MINE));
    assert!(matches!(result, Err(Error::ToolFolder)), "{result:?}");
    let result = plan(sandbox.file("session/auth.json", MINE));
    assert!(matches!(result, Err(Error::LoginFile)), "{result:?}");
}

#[test]
fn a_toml_key_is_written_and_undone_the_same_way() {
    let sandbox = Sandbox::new("key-toml");
    let text = "# mine\r\nmodel = \"x\"\r\n\r\n[tui]\r\ntheme = \"y\" # keep\r\n";
    let file = sandbox.file("session/config.toml", text);
    let (key, value) = (["tui", "status_line"], "[\"context-used\"]");

    let plan = adapter().plan_key(&file, |text| settings_key_toml::add_key(text, &key, value));
    let plan = plan.unwrap();
    assert_eq!(plan.added(), "status_line = [\"context-used\"]");
    let receipt = apply(&plan);
    assert_eq!(read(&receipt.backup), text);
    assert_ne!(read(&file), text);

    let undo = adapter().plan_key(&file, |text| {
        settings_key_toml::remove_key(text, &key, value)
    });
    apply(&undo.unwrap());
    assert_eq!(read(&file), text);
}

#[test]
fn the_preview_of_a_removal_shows_the_whole_member() {
    let sandbox = Sandbox::new("key-preview");
    let file = settings(&sandbox, r#"{"a":1,"b":1}"#);

    let plan = adapter().plan_key(&file, |text| remove_key(text, &["b"], "1"));
    let plan = plan.unwrap();

    assert_eq!((plan.added(), plan.removed()), ("", r#","b":1"#));
}

#[test]
fn a_removal_whose_copy_path_would_be_too_long_is_refused() {
    let sandbox = Sandbox::new("key-long-path");
    let mut folder = sandbox.dir("session");
    // The file fits in the 4096 characters of a path, the path of its copy does not.
    let target = 4090 - "/settings.json".len();
    loop {
        let left = target - folder.to_str().unwrap().len();
        if left == 0 {
            break;
        }
        // One character goes to the separator; no name is left without one.
        let name = if left > 202 { 200 } else { left - 1 };
        folder.push("a".repeat(name));
    }
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("settings.json");
    assert_eq!(file.to_str().unwrap().len(), 4090);
    let text = format!("{{{MEMBER} \"a\": 1}}");
    fs::write(&file, &text).unwrap();

    let result = plan_remove(&file);

    assert!(
        matches!(result, Err(Error::File(FileError::BadPath))),
        "{result:?}"
    );
    assert_untouched(&file, &text);
}
