//! The organize service on real temporary folders.

#[path = "common/temp.rs"]
mod temp;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ads_adapter_fs::Reason;
use ads_core::gate::{AbsPath, GatePolicy, HostFacts};
use ads_core::organize::{ConsentError, OrganizePolicy, PlanError};
use ads_daemon::organize::{OrganizeError, OrganizeService, enabled_by_default, enabled_in};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Folder {
    base: PathBuf,
    work: PathBuf,
}

impl Folder {
    fn new(name: &str) -> Self {
        let base = temp::directory().join(format!(
            "organize-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let work = base.join("work");
        fs::create_dir_all(&work).unwrap();
        Self { base, work }
    }

    fn file(&self, name: &str, content: &str) {
        fs::write(self.work.join(name), content).unwrap();
    }

    fn service(&self, enabled: bool) -> OrganizeService {
        self.service_with(enabled, OrganizePolicy::recommended())
    }

    fn service_with(&self, enabled: bool, policy: OrganizePolicy) -> OrganizeService {
        let home = self.base.join("fake-home");
        let gate = GatePolicy::from_toml_str(
            "",
            &HostFacts {
                user_home: home.to_str().unwrap(),
            },
        )
        .unwrap()
        .with_work_roots(vec![AbsPath::parse(self.work.to_str().unwrap()).unwrap()]);
        OrganizeService::new(enabled, policy, gate, Vec::new())
    }

    fn tree(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        walk(&self.work, &self.work, &mut found);
        found
    }
}

fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            found.insert(rel, "<dir>".to_owned());
            walk(root, &path, found);
        } else {
            found.insert(rel, fs::read_to_string(&path).unwrap());
        }
    }
}

#[test]
fn the_installer_default_keeps_organization_off() {
    assert!(!enabled_by_default());
    assert!(enabled_in("file_organization_enabled = true"));
    assert!(!enabled_in("file_organization_enabled = \"yes\""));
    assert!(!enabled_in("not toml ["));
    assert!(!enabled_in(""));
}

#[test]
fn a_dry_run_lists_and_plans_without_touching_the_disk() {
    let folder = Folder::new("dry");
    folder.file("a.jpg", "jpeg");
    folder.file("notes.txt", "text");
    fs::create_dir(folder.work.join("sub")).unwrap();
    let before = folder.tree();
    let plan = folder.service(true).dry_run(&folder.work).unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.moves.as_slice().len(), 2);
    assert!(plan.moves.as_slice().iter().all(|m| !m.consent));
    assert_eq!(plan.skipped.as_slice().len(), 1);
    assert_eq!(folder.tree(), before);
}

#[test]
fn a_disabled_configuration_refuses_every_operation() {
    let folder = Folder::new("disabled");
    folder.file("a.jpg", "jpeg");
    let plan = folder.service(true).dry_run(&folder.work).unwrap();
    let before = folder.tree();
    let off = folder.service(false);
    assert!(matches!(
        off.dry_run(&folder.work),
        Err(OrganizeError::Disabled)
    ));
    assert!(matches!(
        off.apply(&folder.work, &plan, &["a.jpg"]),
        Err(OrganizeError::Disabled)
    ));
    assert_eq!(folder.tree(), before);
}

#[test]
fn an_apply_without_consent_moves_nothing() {
    let folder = Folder::new("no-consent");
    folder.file("a.jpg", "jpeg");
    let service = folder.service(true);
    let plan = service.dry_run(&folder.work).unwrap();
    let before = folder.tree();
    assert!(matches!(
        service.apply(&folder.work, &plan, &[]),
        Err(OrganizeError::NoConsent)
    ));
    assert!(matches!(
        service.apply(&folder.work, &plan, &["missing.jpg"]),
        Err(OrganizeError::Consent(ConsentError::UnknownItem(_)))
    ));
    assert_eq!(folder.tree(), before);
}

#[test]
fn only_the_consented_items_move_and_each_one_is_backed_up() {
    let folder = Folder::new("apply");
    folder.file("a.jpg", "jpeg");
    folder.file("notes.txt", "text");
    folder.file("data.bin", "bytes");
    let service = folder.service(true);
    let plan = service.dry_run(&folder.work).unwrap();
    let outcome = service
        .apply(&folder.work, &plan, &["a.jpg", "notes.txt"])
        .unwrap();
    assert_eq!(outcome.moved.len(), 2);
    assert!(outcome.failed.is_none());
    let tree = folder.tree();
    assert_eq!(tree.get("images/a.jpg").map(String::as_str), Some("jpeg"));
    assert_eq!(
        tree.get("documents/notes.txt").map(String::as_str),
        Some("text")
    );
    assert_eq!(tree.get("data.bin").map(String::as_str), Some("bytes"));
    assert!(!tree.contains_key("a.jpg") && !tree.contains_key("notes.txt"));
    for item in &outcome.moved {
        let backup = folder.work.join(&item.backup);
        let source = folder.work.join(&item.destination);
        assert_eq!(
            fs::read_to_string(backup).unwrap(),
            fs::read_to_string(source).unwrap()
        );
    }
}

#[test]
fn consent_carried_by_the_plan_is_not_taken_as_consent() {
    let folder = Folder::new("forged");
    folder.file("a.jpg", "jpeg");
    folder.file("b.png", "png");
    let service = folder.service(true);
    let plan = service.dry_run(&folder.work).unwrap();
    let mut fields = plan.into_fields();
    fields.dry_run = false;
    let mut moves = fields.moves.into_vec();
    for item in &mut moves {
        item.consent = true;
    }
    fields.moves = ads_contracts::RecordOrganizePlanV1Moves::new(moves).unwrap();
    let forged = ads_contracts::RecordOrganizePlanV1::new(fields).unwrap();
    let outcome = service.apply(&folder.work, &forged, &["a.jpg"]).unwrap();
    assert_eq!(outcome.moved.len(), 1);
    assert!(folder.work.join("b.png").exists());
}

#[test]
fn a_folder_that_changed_since_the_dry_run_is_refused() {
    let folder = Folder::new("changed");
    folder.file("a.jpg", "jpeg");
    let service = folder.service(true);
    let plan = service.dry_run(&folder.work).unwrap();
    folder.file("late.jpg", "new");
    let before = folder.tree();
    match service.apply(&folder.work, &plan, &["a.jpg"]) {
        Err(OrganizeError::Apply(failure)) => {
            assert_eq!(failure.stop.reason, Reason::Changed);
            assert!(failure.outcome.moved.is_empty());
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(folder.tree(), before);
}

#[test]
fn a_plan_of_another_folder_is_refused() {
    let folder = Folder::new("mismatch");
    let other = Folder::new("mismatch-other");
    folder.file("a.jpg", "jpeg");
    other.file("a.jpg", "jpeg");
    let plan = other.service(true).dry_run(&other.work).unwrap();
    let before = folder.tree();
    assert!(matches!(
        folder.service(true).apply(&folder.work, &plan, &["a.jpg"]),
        Err(OrganizeError::RootMismatch)
    ));
    assert_eq!(folder.tree(), before);
}

#[test]
fn the_configured_entry_ceiling_applies_to_the_listing() {
    let folder = Folder::new("ceiling");
    for name in ["a.jpg", "b.jpg", "c.jpg"] {
        folder.file(name, "x");
    }
    let policy = OrganizePolicy::parse(&format!(
        "{}\n",
        ads_core::organize::DEFAULT_POLICY.replace("max_entries = 10000", "max_entries = 2")
    ))
    .unwrap();
    let before = folder.tree();
    assert!(matches!(
        folder.service_with(true, policy).dry_run(&folder.work),
        Err(OrganizeError::Plan(PlanError::TooManyEntries {
            limit: 2,
            ..
        }))
    ));
    assert_eq!(folder.tree(), before);
}

#[test]
fn a_folder_outside_the_work_roots_gets_no_plan() {
    let folder = Folder::new("outside");
    let other = Folder::new("outside-other");
    other.file("a.jpg", "jpeg");
    assert!(matches!(
        folder.service(true).dry_run(&other.work),
        Err(OrganizeError::Plan(PlanError::RootOutsideAllowedRoots))
    ));
}
