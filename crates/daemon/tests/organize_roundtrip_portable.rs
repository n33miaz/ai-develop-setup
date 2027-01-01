//! Carries an approval from one machine profile to a clean one through an exported file.

#[path = "common/temp.rs"]
mod temp;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ads_contracts::{
    CommonAbspathV2, RecordOrganizePlanV1, RecordOrganizePlanV1EntryName,
    RecordOrganizePlanV1Moves, RecordOrganizePortableV1,
};
use ads_core::gate::{AbsPath, GatePolicy, HostFacts};
use ads_core::organization_drift::{ChangeKind, Rule};
use ads_core::organize::portable::PortableError;
use ads_core::organize::{self, Fence, OrganizePolicy, PlanError, VerifyError};
use ads_daemon::organize::{
    OrganizeError, OrganizeService, RULES_BACKUP_FILE, RULES_FILE, SYNC_BACKUP_FILE, SYNC_FILE,
};
use ads_private_dir::{ControlDir, Identity};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// One machine: its own home, CLI profile and product folder, all inside a test folder that
/// is also the work root, so only the protections can refuse what lies in it.
struct Machine {
    base: PathBuf,
    home: PathBuf,
    cli_profile: PathBuf,
    product: PathBuf,
}

impl Machine {
    fn new(name: &str) -> Self {
        let base = temp::directory().join(format!(
            "organize-portable-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let home = base.join("home-of-the-owner");
        let cli_profile = base.join("cli-profile");
        let product = base.join("product-state");
        for dir in [&home, &cli_profile, &product] {
            fs::create_dir_all(dir).unwrap();
        }
        Self {
            base,
            home,
            cli_profile,
            product,
        }
    }

    fn folder(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let folder = self.base.join(name);
        fs::create_dir_all(&folder).unwrap();
        for (file, content) in files {
            fs::write(folder.join(file), content).unwrap();
        }
        folder
    }

    fn gate(&self) -> GatePolicy {
        GatePolicy::from_toml_str(
            "",
            &HostFacts {
                user_home: self.home.to_str().unwrap(),
            },
        )
        .unwrap()
        .with_work_roots(vec![abs(&self.base)])
        .with_product_paths([abs(&self.product)])
    }

    fn service(&self) -> OrganizeService {
        OrganizeService::new(
            true,
            OrganizePolicy::recommended(),
            self.gate(),
            vec![abs(&self.cli_profile)],
        )
    }
}

fn abs(path: &Path) -> AbsPath {
    AbsPath::parse(path.to_str().unwrap()).unwrap()
}

/// Every file under `dir` with its content, outside the backup folder.
fn files(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with(".ads-backup") {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
                found.insert(
                    relative.replace('\\', "/"),
                    fs::read_to_string(&path).unwrap(),
                );
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(dir, dir, &mut found);
    found
}

fn expected(files: &[(&str, &str)]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(name, content)| ((*name).to_owned(), (*content).to_owned()))
        .collect()
}

fn with_root(plan: &RecordOrganizePlanV1, root: &Path) -> RecordOrganizePlanV1 {
    let mut fields = plan.clone().into_fields();
    fields.root = CommonAbspathV2::new(abs(root).to_string()).unwrap();
    RecordOrganizePlanV1::new(fields).unwrap()
}

const APPROVED: [&str; 3] = ["photo.jpg", "report.pdf", "song.mp3"];

#[test]
fn an_exported_file_is_planned_applied_and_verified_on_a_clean_profile() {
    let first = Machine::new("a");
    let source = first.folder(
        "downloads",
        &[
            ("photo.jpg", "a-photo"),
            ("report.pdf", "a-report"),
            ("song.mp3", "a-song"),
            ("private-diary.txt", "a-diary"),
            (".env", "PLACEHOLDER_NAME=placeholder-value"),
        ],
    );
    let service = first.service();
    let plan = service.dry_run(&source).unwrap();
    let record = service.export(&plan, &APPROVED).unwrap();
    let exported = first.base.join("organization.json");
    fs::write(&exported, serde_json::to_string_pretty(&record).unwrap()).unwrap();

    // The whole file, so nothing else (path, identifier, content, other name) can be in it.
    let text = fs::read_to_string(&exported).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        serde_json::json!({"version": 1, "items": [
            {"source": "photo.jpg", "category": "images"},
            {"source": "report.pdf", "category": "documents"},
            {"source": "song.mp3", "category": "audio"},
        ]})
    );

    let second = Machine::new("b");
    let start = [
        ("photo.jpg", "b-photo"),
        ("report.pdf", "b-report"),
        ("song.mp3", "b-song"),
        ("unrelated.zip", "b-zip"),
    ];
    let target = second.folder("inbox", &start);
    let service = second.service();
    let record: RecordOrganizePortableV1 = serde_json::from_str(&text).unwrap();
    let imported = service.import(&target, &record).unwrap();

    assert!(imported.plan.dry_run);
    assert!(imported.plan.moves.as_slice().iter().all(|m| !m.consent));
    assert_eq!(imported.matched.approvable, APPROVED);
    assert!(imported.matched.unmatched.is_empty());
    assert_eq!(files(&target), expected(&start));

    let gate = second.gate();
    let profiles = [abs(&second.cli_profile)];
    let fence = Fence {
        gate: &gate,
        cli_profiles: &profiles,
    };
    organize::verify(&imported.plan, &OrganizePolicy::recommended(), &fence).unwrap();

    let names: Vec<&str> = imported
        .matched
        .approvable
        .iter()
        .map(String::as_str)
        .collect();
    let outcome = service.apply(&target, &imported.plan, &names).unwrap();

    assert!(outcome.failed.is_none());
    assert!(outcome.not_attempted.is_empty());
    assert_eq!(
        files(&target),
        expected(&[
            ("images/photo.jpg", "b-photo"),
            ("documents/report.pdf", "b-report"),
            ("audio/song.mp3", "b-song"),
            ("unrelated.zip", "b-zip"),
        ])
    );
    let moved: Vec<&str> = outcome.moved.iter().map(|m| m.source.as_str()).collect();
    assert_eq!(moved, APPROVED);
    for item in &outcome.moved {
        assert_eq!(
            fs::read(target.join(&item.backup)).unwrap(),
            fs::read(target.join(&item.destination)).unwrap()
        );
    }
}

#[test]
fn nothing_is_exported_from_or_imported_into_a_protected_folder() {
    let machine = Machine::new("protected");
    let source = machine.folder("downloads", &[("photo.jpg", "bytes")]);
    let service = machine.service();
    let plan = service.dry_run(&source).unwrap();
    let record = service.export(&plan, &["photo.jpg"]).unwrap();

    let protected = [
        machine.home.clone(),
        machine.cli_profile.clone(),
        machine.cli_profile.join("nested"),
        machine.product.clone(),
        machine.base.join(".claude-second"),
        machine.base.join("repository").join(".git"),
    ];
    for folder in &protected {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("photo.jpg"), "kept").unwrap();

        let refused = service.export(&with_root(&plan, folder), &["photo.jpg"]);
        assert!(refused.is_err(), "exported from {folder:?}");
        let refused = service.import(folder, &record);
        assert!(refused.is_err(), "imported into {folder:?}");
        assert_eq!(files(folder)["photo.jpg"], "kept");
    }
}

#[test]
fn credential_and_hidden_files_cannot_be_exported() {
    let machine = Machine::new("secrets");
    let login = machine.folder("login", &[("photo.jpg", "bytes"), ("auth.json", "{}")]);
    let service = machine.service();
    assert!(matches!(
        service.dry_run(&login),
        Err(OrganizeError::Plan(PlanError::RootIsCliConfig))
    ));

    let source = machine.folder("downloads", &[("photo.jpg", "bytes"), (".env", "A=b")]);
    let plan = service.dry_run(&source).unwrap();
    assert!(matches!(
        service.export(&plan, &[".env"]),
        Err(OrganizeError::Portable(_))
    ));

    // A plan edited by hand to move a credential file is refused whole.
    let mut fields = plan.into_fields();
    let mut moves = fields.moves.into_vec();
    moves[0].source = RecordOrganizePlanV1EntryName::new("auth.json").unwrap();
    fields.moves = RecordOrganizePlanV1Moves::new(moves).unwrap();
    let edited = RecordOrganizePlanV1::new(fields).unwrap();
    assert!(matches!(
        service.export(&edited, &["auth.json"]),
        Err(OrganizeError::Portable(PortableError::Refused(
            VerifyError::Move { index: 0 }
        )))
    ));
}

#[test]
fn rules_are_exported_with_a_copy_and_never_overwritten() {
    let machine = Machine::new("rules");
    let folder = machine.folder("exported", &[("private-notes.txt", "kept")]);
    let service = machine.service();

    service.export_rules(&folder).unwrap();

    let written = files(&folder);
    let text = &written[RULES_FILE];
    assert_eq!(&written[RULES_BACKUP_FILE], text);
    assert!(text.starts_with("version = 1\n"), "{text}");
    assert!(text.contains("images = ["), "{text}");
    assert!(!text.contains("private-notes"), "{text}");
    assert!(!text.contains("home-of-the-owner"), "{text}");

    for taken in [RULES_FILE, RULES_BACKUP_FILE] {
        let other = machine.folder(&format!("taken-{taken}"), &[(taken, "mine")]);
        let refused = service.export_rules(&other).unwrap_err();
        assert!(matches!(refused, OrganizeError::Write(_)), "{refused}");
        assert_eq!(
            files(&other),
            BTreeMap::from([(taken.to_owned(), "mine".to_owned())])
        );
    }

    for protected in [&machine.home, &machine.cli_profile, &machine.product] {
        let refused = service.export_rules(protected).unwrap_err();
        assert!(matches!(refused, OrganizeError::Plan(_)), "{refused}");
        assert!(files(protected).is_empty());
    }
}

#[test]
fn imported_rules_give_the_same_dry_run_plan_on_a_clean_profile() {
    let policy = OrganizePolicy::parse(
        &organize::DEFAULT_POLICY
            .replace("images =", "pictures =")
            .replace("\"other\"", "\"unsorted\""),
    )
    .unwrap();
    let start = [("photo.jpg", "a-photo"), ("notes.unknown", "a-note")];
    let first = Machine::new("rules-a");
    let service = OrganizeService::new(true, policy, first.gate(), vec![abs(&first.cli_profile)]);
    let out = first.folder("exported", &[]);
    service.export_rules(&out).unwrap();
    let wanted = service.dry_run(&first.folder("downloads", &start)).unwrap();

    let second = Machine::new("rules-b");
    let carried = second.folder("carried", &[]);
    fs::copy(out.join(RULES_FILE), carried.join(RULES_FILE)).unwrap();
    let target = second.folder("inbox", &start);
    let imported = second.service().import_rules(&carried).unwrap();
    let plan = imported.dry_run(&target).unwrap();

    let moves = |plan: &RecordOrganizePlanV1| -> Vec<(String, String)> {
        plan.moves
            .as_slice()
            .iter()
            .map(|m| (m.source.to_string(), m.destination.to_string()))
            .collect()
    };
    assert_eq!(moves(&plan), moves(&wanted));
    assert_eq!(plan.skipped, wanted.skipped);
    assert!(plan.dry_run);
    assert!(plan.moves.as_slice().iter().all(|m| !m.consent));
    assert_eq!(files(&target), expected(&start));

    imported.apply(&target, &plan, &["photo.jpg"]).unwrap();
    assert_eq!(
        files(&target),
        expected(&[
            ("pictures/photo.jpg", "a-photo"),
            ("notes.unknown", "a-note")
        ])
    );
}

#[test]
fn rule_drift_is_empty_when_exported_rules_match() {
    let machine = Machine::new("rules-match");
    let folder = machine.folder("carried", &[]);
    let service = machine.service();
    service.export_rules(&folder).unwrap();

    assert!(service.detect_rule_drift(&folder, None).unwrap().is_empty());
}

#[test]
fn rule_drift_reports_local_and_remote_changes_without_writing() {
    let machine = Machine::new("rules-drift");
    let baseline = OrganizePolicy::recommended();
    let local_policy = OrganizePolicy::parse(
        &organize::DEFAULT_POLICY.replace("other_folder = \"other\"", "other_folder = \"local\""),
    )
    .unwrap();
    let remote_policy = OrganizePolicy::parse(
        &organize::DEFAULT_POLICY
            .replace("other_folder = \"other\"", "other_folder = \"remote\"")
            .replace("images = [", "pictures = ["),
    )
    .unwrap();
    let folder = machine.folder("carried", &[]);
    let remote = OrganizeService::new(
        true,
        remote_policy,
        machine.gate(),
        vec![abs(&machine.cli_profile)],
    );
    remote.export_rules(&folder).unwrap();
    let before = fs::read(folder.join(RULES_FILE)).unwrap();
    let local = OrganizeService::new(
        true,
        local_policy,
        machine.gate(),
        vec![abs(&machine.cli_profile)],
    );
    let last_sync = ads_core::organize::rules::render(&baseline).unwrap();

    let changes = local
        .detect_rule_drift(&folder, Some(last_sync.as_bytes()))
        .unwrap();

    assert!(
        changes.iter().any(|change| {
            change.rule == Rule::OtherFolder && change.kind == ChangeKind::Conflict
        })
    );
    assert!(changes.iter().any(|change| {
        change.rule == Rule::Folder("pictures".to_owned()) && change.kind == ChangeKind::Added
    }));
    assert_eq!(fs::read(folder.join(RULES_FILE)).unwrap(), before);
}

#[test]
fn rules_are_not_read_from_protected_folders_links_or_oversized_files() {
    let machine = Machine::new("rules-refused");
    let folder = machine.folder("exported", &[]);
    let service = machine.service();
    service.export_rules(&folder).unwrap();
    let text = fs::read_to_string(folder.join(RULES_FILE)).unwrap();

    for protected in [&machine.home, &machine.cli_profile, &machine.product] {
        fs::write(protected.join(RULES_FILE), &text).unwrap();
        assert!(matches!(
            service.import_rules(protected),
            Err(OrganizeError::Plan(_))
        ));
        assert!(matches!(
            service.detect_rule_drift(protected, None),
            Err(OrganizeError::Plan(_))
        ));
    }

    let linked = machine.folder("linked", &[]);
    fs::hard_link(folder.join(RULES_FILE), linked.join(RULES_FILE)).unwrap();
    assert!(matches!(
        service.import_rules(&linked),
        Err(OrganizeError::Read(_))
    ));
    assert!(matches!(
        service.detect_rule_drift(&linked, None),
        Err(OrganizeError::Read(_))
    ));

    #[cfg(unix)]
    {
        let symlinked = machine.folder("symlinked", &[]);
        std::os::unix::fs::symlink(folder.join(RULES_BACKUP_FILE), symlinked.join(RULES_FILE))
            .unwrap();
        assert!(matches!(
            service.import_rules(&symlinked),
            Err(OrganizeError::Read(_))
        ));
        assert!(matches!(
            service.detect_rule_drift(&symlinked, None),
            Err(OrganizeError::Read(_))
        ));
    }

    let large = format!("{text}#{}", "x".repeat(70_000));
    let oversized = machine.folder("oversized", &[(RULES_FILE, large.as_str())]);
    assert!(matches!(
        service.import_rules(&oversized),
        Err(OrganizeError::Read(_))
    ));
    assert!(matches!(
        service.detect_rule_drift(&oversized, None),
        Err(OrganizeError::Read(_))
    ));

    assert!(matches!(
        service.import_rules(&machine.folder("empty", &[])),
        Err(OrganizeError::Read(_))
    ));
}

#[test]
fn accepted_rule_changes_become_a_new_dry_run_plan() {
    let machine = Machine::new("rules-sync");
    let remote = OrganizeService::new(
        true,
        OrganizePolicy::parse(
            &organize::DEFAULT_POLICY
                .replace("other_folder = \"other\"", "other_folder = \"remote\""),
        )
        .unwrap(),
        machine.gate(),
        vec![abs(&machine.cli_profile)],
    );
    let carried = machine.folder("carried", &[]);
    remote.export_rules(&carried).unwrap();
    let inbox = machine.folder("inbox", &[("unknown.zzz", "content")]);
    let local = machine.service();
    let offered = local.detect_rule_drift(&carried, None).unwrap();

    assert!(matches!(
        local.plan_rule_changes(&carried, None, &[], &inbox),
        Err(OrganizeError::NoConsent)
    ));
    let (synced, plan) = local
        .plan_rule_changes(&carried, None, &offered, &inbox)
        .unwrap();

    assert!(plan.dry_run);
    assert!(plan.moves.as_slice().iter().all(|item| !item.consent));
    assert_eq!(
        plan.moves.as_slice()[0].destination.as_str(),
        "remote/unknown.zzz"
    );
    assert_eq!(files(&inbox), expected(&[("unknown.zzz", "content")]));
    assert_eq!(local.detect_rule_drift(&carried, None).unwrap(), offered);

    synced.apply(&inbox, &plan, &["unknown.zzz"]).unwrap();
    assert_eq!(
        files(&inbox),
        expected(&[("remote/unknown.zzz", "content")])
    );

    let next = synced.next_last_sync(&carried, None).unwrap().unwrap();
    assert_eq!(
        synced
            .detect_rule_drift(&carried, Some(next.as_bytes()))
            .unwrap(),
        []
    );
}

#[test]
fn accepted_rules_and_the_last_sync_are_saved_with_the_replaced_state() {
    let machine = Machine::new("rules-save");
    let remote = OrganizeService::new(
        true,
        OrganizePolicy::parse(
            &organize::DEFAULT_POLICY
                .replace("other_folder = \"other\"", "other_folder = \"remote\""),
        )
        .unwrap(),
        machine.gate(),
        vec![abs(&machine.cli_profile)],
    );
    let carried = machine.folder("carried", &[]);
    remote.export_rules(&carried).unwrap();
    let inbox = machine.folder("inbox", &[("unknown.zzz", "content")]);
    let local = machine.service();
    let path = machine.base.join("sync-state");
    let state = ControlDir::open(&path, &Identity::current().unwrap()).unwrap();
    assert!(local.saved_rule_sync(&state).unwrap().is_none());

    let offered = local.detect_rule_drift(&carried, None).unwrap();
    let (synced, _) = local
        .plan_rule_changes(&carried, None, &offered, &inbox)
        .unwrap();
    assert!(!path.join(SYNC_FILE).exists(), "a plan saves nothing");
    synced.save_rule_sync(&state, &carried, None).unwrap();

    let (restored, last_sync) = local.saved_rule_sync(&state).unwrap().unwrap();
    let last_sync = last_sync.unwrap();
    assert_eq!(
        restored
            .detect_rule_drift(&carried, Some(last_sync.as_bytes()))
            .unwrap(),
        []
    );
    assert_eq!(
        restored.dry_run(&inbox).unwrap().moves.as_slice()[0]
            .destination
            .as_str(),
        "remote/unknown.zzz"
    );
    assert_eq!(files(&inbox), expected(&[("unknown.zzz", "content")]));

    let first = fs::read(path.join(SYNC_FILE)).unwrap();
    restored
        .save_rule_sync(&state, &carried, Some(last_sync.as_bytes()))
        .unwrap();
    assert_eq!(fs::read(path.join(SYNC_BACKUP_FILE)).unwrap(), first);

    fs::write(path.join(SYNC_FILE), "not a state").unwrap();
    assert!(matches!(
        local.saved_rule_sync(&state),
        Err(OrganizeError::SavedState)
    ));
}
