//! What `plan` and `apply` write in an instructions file, on real temporary folders.

mod common;
mod instructions_support;

use std::fs;

use ads_adapter_fs::instructions::{Change, Error, Settings, Targets, Tool};
use common::Sandbox;
use instructions_support::{BLOCK_V1, BLOCK_V2, DAY, allow, claude, names, snapshot, targets};

#[test]
fn text_outside_the_markers_is_kept_byte_for_byte() {
    let sandbox = Sandbox::new("instructions-outside");
    let (file, targets) = claude(&sandbox);
    let head = "# mine\r\nsecret-outside line\n\n";
    let tail = "\n\ntail without newline at the end";
    fs::write(&file, format!("{head}{BLOCK_V1}{tail}")).unwrap();

    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Replace);
    assert!(
        !plan.diff().contains("secret-outside"),
        "the diff shows only the block"
    );
    assert!(plan.diff().contains("- old rule") && plan.diff().contains("+ new rule"));
    let applied = targets.apply(&plan, DAY, allow).unwrap();

    let written = fs::read_to_string(&file).unwrap();
    assert_eq!(written, format!("{head}{}{tail}", BLOCK_V2.trim_end()));
    let backup = applied.backup.unwrap();
    assert_eq!(backup, file.with_file_name("CLAUDE.md.antes-2026-12-03"));
    assert_eq!(
        fs::read_to_string(backup).unwrap(),
        format!("{head}{BLOCK_V1}{tail}")
    );
}

#[test]
fn plan_writes_nothing() {
    let sandbox = Sandbox::new("instructions-plan");
    let profile = sandbox.dir("profile");
    let codex = sandbox.dir("codex");
    let gemini = sandbox.dir("gemini");
    fs::write(profile.join("CLAUDE.md"), format!("keep\n{BLOCK_V1}\n")).unwrap();
    fs::write(codex.join("AGENTS.md"), "no markers here").unwrap();
    let targets = targets(&[
        (Tool::Claude, &profile.join("CLAUDE.md")),
        (Tool::Codex, &codex.join("AGENTS.md")),
        (Tool::Antigravity, &gemini.join("GEMINI.md")),
    ]);
    let before: Vec<_> = [&profile, &codex, &gemini].map(|dir| snapshot(dir)).into();

    let changes: Vec<Change> = [
        profile.join("CLAUDE.md"),
        codex.join("AGENTS.md"),
        gemini.join("GEMINI.md"),
    ]
    .iter()
    .map(|file| targets.plan(file, BLOCK_V2).unwrap().change())
    .collect();

    assert_eq!(changes, [Change::Replace, Change::Append, Change::Create]);
    let after: Vec<_> = [&profile, &codex, &gemini].map(|dir| snapshot(dir)).into();
    assert_eq!(before, after);
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn applying_twice_changes_nothing_the_second_time() {
    let sandbox = Sandbox::new("instructions-idempotent");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, "mine\n").unwrap();

    let first = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(first.change(), Change::Append);
    targets.apply(&first, DAY, allow).unwrap();
    let once = fs::read(&file).unwrap();
    assert_eq!(once, format!("mine\n\n{BLOCK_V2}").into_bytes());
    let folder = snapshot(file.parent().unwrap());

    let second = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(second.change(), Change::Unchanged);
    let applied = targets.apply(&second, DAY, allow).unwrap();
    assert!(applied.backup.is_none());
    assert_eq!(folder, snapshot(file.parent().unwrap()));
}

#[test]
fn a_missing_file_is_created_with_only_the_block() {
    let sandbox = Sandbox::new("instructions-create");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Create);
    assert!(plan.before().is_none());
    let applied = targets.apply(&plan, DAY, allow).unwrap();
    assert!(applied.backup.is_none());
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V2);
    let names: Vec<_> = snapshot(file.parent().unwrap()).into_keys().collect();
    assert_eq!(names, ["CLAUDE.md"]);
}

#[test]
fn the_folder_is_never_created() {
    let sandbox = Sandbox::new("instructions-no-folder");
    let file = sandbox.path("missing").join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(!sandbox.path("missing").exists());
}

#[test]
fn a_byte_order_mark_before_the_block_is_kept() {
    let sandbox = Sandbox::new("instructions-bom");
    let (file, targets) = claude(&sandbox);
    let before = format!("\u{feff}{BLOCK_V1}\nmine\n");
    fs::write(&file, &before).unwrap();

    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Replace);
    let applied = targets.apply(&plan, DAY, allow).unwrap();

    let written = fs::read(&file).unwrap();
    assert!(written.starts_with(b"\xef\xbb\xbf<!--"));
    let expected = format!("\u{feff}{}\nmine\n", BLOCK_V2.trim_end());
    assert_eq!(written, expected.into_bytes());
    assert_eq!(
        fs::read(applied.backup.unwrap()).unwrap(),
        before.into_bytes()
    );
    let again = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(again.change(), Change::Unchanged);
}

#[test]
fn invalid_markers_in_the_file_are_refused_without_writing() {
    let sandbox = Sandbox::new("instructions-markers");
    let (file, targets) = claude(&sandbox);
    let cases = [
        (
            "<!-- ads:begin instructions v1 -->\nno end\n",
            "unpaired begin",
        ),
        ("<!-- ads:end -->\n", "lone end"),
        (
            "<!-- ads:end -->\n<!-- ads:begin instructions v1 -->\n",
            "out of order",
        ),
        (&*format!("{BLOCK_V1}\n{BLOCK_V1}\n"), "repeated"),
        (
            "text <!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "inside a line",
        ),
        (
            "mine\n\u{feff}<!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "byte order mark past the start",
        ),
        (
            "\u{feff}\u{feff}<!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "two byte order marks",
        ),
        (
            "\u{feff}text <!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "inside a line after a byte order mark",
        ),
    ];
    for (content, case) in cases {
        fs::write(&file, content).unwrap();
        let result = targets.plan(&file, BLOCK_V2);
        assert!(
            matches!(result, Err(Error::BadMarkers)),
            "{case}: {result:?}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), content, "{case}");
    }
    fs::write(
        &file,
        "<!-- ads:begin instructions v9 -->\nfuture\n<!-- ads:end -->\n",
    )
    .unwrap();
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::UnknownVersion)
    ));
    let names: Vec<_> = snapshot(file.parent().unwrap()).into_keys().collect();
    assert_eq!(names, ["CLAUDE.md"]);
}

#[test]
fn rendered_text_that_is_not_one_block_is_refused() {
    let sandbox = Sandbox::new("instructions-rendered");
    let (file, targets) = claude(&sandbox);
    for rendered in [
        "no markers",
        "<!-- ads:begin instructions v1 -->\nno end",
        "prefix\n<!-- ads:begin instructions v1 -->\n<!-- ads:end -->",
        "<!-- ads:begin instructions v1 -->\n<!-- ads:end -->\nsuffix",
        "\u{feff}<!-- ads:begin instructions v1 -->\n<!-- ads:end -->",
    ] {
        assert!(
            matches!(targets.plan(&file, rendered), Err(Error::BadRendered)),
            "{rendered}"
        );
    }
}

#[test]
fn a_plan_larger_than_the_limit_of_apply_writes_nothing() {
    let sandbox = Sandbox::new("instructions-apply-limit");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let small = Settings::from_toml_str("max_file_bytes = 32").unwrap();
    let strict = Targets::new(vec![(Tool::Claude, file.clone())], small).unwrap();

    let result = strict.apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));
    assert!(matches!(result, Err(Error::TooLarge)), "{result:?}");
    assert!(names(file.parent().unwrap()).is_empty());
}

fn block_of(bytes: usize) -> String {
    let frame = "<!-- ads:begin instructions v1 -->\n\n<!-- ads:end -->".len();
    format!(
        "<!-- ads:begin instructions v1 -->\n{}\n<!-- ads:end -->\n",
        "x".repeat(bytes - frame)
    )
}

#[test]
fn a_block_above_the_cap_is_refused_and_nothing_is_written() {
    let sandbox = Sandbox::new("instructions-block-cap");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let before = snapshot(file.parent().unwrap());

    let plan = targets.plan(&file, &block_of(8192)).unwrap();
    assert_eq!((plan.block_bytes(), plan.max_block_bytes()), (8192, 8192));

    let result = targets.plan(&file, &block_of(8193));
    assert!(
        matches!(
            result,
            Err(Error::BlockTooLarge {
                bytes: 8193,
                cap: 8192
            })
        ),
        "{result:?}"
    );
    assert_eq!(snapshot(file.parent().unwrap()), before);
}

#[test]
fn apply_checks_the_block_against_its_own_cap() {
    let sandbox = Sandbox::new("instructions-block-cap-apply");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let small = Settings::from_toml_str("max_block_bytes = 32").unwrap();
    let strict = Targets::new(vec![(Tool::Claude, file.clone())], small).unwrap();

    let result = strict.apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));
    assert!(
        matches!(result, Err(Error::BlockTooLarge { cap: 32, .. })),
        "{result:?}"
    );
    assert!(names(file.parent().unwrap()).is_empty());
}

#[test]
fn a_bad_day_is_refused_before_anything() {
    let sandbox = Sandbox::new("instructions-day");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    for day in [
        "2026-12-3",
        "../x/../12",
        "2026/12/03",
        "20261203xx",
        "2026é1203",
    ] {
        assert!(
            matches!(targets.apply(&plan, day, allow), Err(Error::BadDay)),
            "{day}"
        );
    }
    assert!(!file.exists());
}

#[test]
fn settings_refuse_zero_and_unknown_keys() {
    assert!(matches!(
        Settings::from_toml_str("max_backups = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("max_file_bytes = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("max_diff_cells = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("max_block_bytes = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("other = 1"),
        Err(Error::BadSettings)
    ));
    let defaults = Settings::defaults();
    assert_eq!(
        (
            defaults.max_file_bytes,
            defaults.max_backups,
            defaults.max_diff_cells,
            defaults.max_block_bytes
        ),
        (1_048_576, 99, 1_000_000, 8192)
    );
}

#[test]
fn a_file_larger_than_the_limit_is_refused() {
    let sandbox = Sandbox::new("instructions-large");
    let file = sandbox.dir("profile").join("CLAUDE.md");
    fs::write(&file, "x".repeat(64)).unwrap();
    let small = Settings::from_toml_str("max_file_bytes = 32").unwrap();
    let targets = Targets::new(vec![(Tool::Claude, file.clone())], small).unwrap();
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::TooLarge)
    ));
}

#[test]
fn an_unchanged_plan_succeeds_on_a_read_only_file() {
    let sandbox = Sandbox::new("instructions-read-only");
    let (file, targets) = claude(&sandbox);
    let text = format!("mine\n\n{BLOCK_V2}");
    fs::write(&file, &text).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Unchanged);
    let original = fs::metadata(&file).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();
    let folder = snapshot(file.parent().unwrap());

    let result = targets.apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));

    fs::set_permissions(&file, original.clone()).unwrap();
    assert_eq!(fs::metadata(&file).unwrap().permissions(), original);
    let applied = result.unwrap();
    assert_eq!(applied.change, Change::Unchanged);
    assert!(applied.backup.is_none());
    assert_eq!(folder, snapshot(file.parent().unwrap()));
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}
