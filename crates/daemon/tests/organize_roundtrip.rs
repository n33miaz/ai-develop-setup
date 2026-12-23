//! Roundtrip integration tests for file organization: backup, dry-run, partial apply, and verification.

#[path = "common/temp.rs"]
mod temp;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ads_core::gate::{AbsPath, GatePolicy, HostFacts};
use ads_core::organize::OrganizePolicy;
use ads_daemon::organize::{OrganizeError, OrganizeService};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct RoundtripFolder {
    base: PathBuf,
    work: PathBuf,
}

impl RoundtripFolder {
    fn new(name: &str) -> Self {
        let base = temp::directory().join(format!(
            "organize-roundtrip-{name}-{}-{}",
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

    fn service(&self) -> OrganizeService {
        let home = self.base.join("fake-home");
        let gate = GatePolicy::from_toml_str(
            "",
            &HostFacts {
                user_home: home.to_str().unwrap(),
            },
        )
        .unwrap()
        .with_work_roots(vec![abs(&self.work)]);
        OrganizeService::new(true, OrganizePolicy::recommended(), gate, Vec::new())
    }

    fn tree(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        walk(&self.work, &self.work, &mut found);
        found
    }
}

fn abs(path: &Path) -> AbsPath {
    AbsPath::parse(path.to_str().unwrap()).unwrap()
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
fn exported_approval_applies_on_another_folder_only_after_consent() {
    let source = RoundtripFolder::new("export");
    source.file("photo.jpg", "jpeg-bytes");
    source.file("notes.txt", "text-notes");
    source.file("gone.pdf", "pdf-bytes");
    let first = source.service();
    let plan = first.dry_run(&source.work).unwrap();
    let record = first.export(&plan, &["photo.jpg", "gone.pdf"]).unwrap();

    let text = serde_json::to_string(&record).unwrap();
    assert!(
        !text.contains("export-") && !text.contains("consent"),
        "{text}"
    );
    assert!(!text.contains("notes.txt"), "{text}");

    let target = RoundtripFolder::new("import");
    target.file("photo.jpg", "other-jpeg");
    target.file("extra.txt", "other-text");
    let before = target.tree();
    let second = target.service();
    let record = serde_json::from_str(&text).unwrap();
    let imported = second.import(&target.work, &record).unwrap();

    assert!(imported.plan.dry_run);
    assert!(imported.plan.moves.as_slice().iter().all(|m| !m.consent));
    assert_eq!(imported.matched.approvable, ["photo.jpg"]);
    assert_eq!(imported.matched.unmatched, ["gone.pdf"]);
    assert!(matches!(
        second.apply(&target.work, &imported.plan, &[]),
        Err(OrganizeError::NoConsent)
    ));
    assert_eq!(target.tree(), before);

    let names: Vec<&str> = imported
        .matched
        .approvable
        .iter()
        .map(String::as_str)
        .collect();
    let outcome = second.apply(&target.work, &imported.plan, &names).unwrap();

    assert_eq!(outcome.moved.len(), 1);
    let tree = target.tree();
    assert_eq!(tree["images/photo.jpg"], "other-jpeg");
    assert_eq!(tree["extra.txt"], "other-text");
}

#[test]
fn dry_run_does_not_create_or_move_any_file() {
    let folder = RoundtripFolder::new("dry-run");
    folder.file("photo.jpg", "jpeg-bytes");
    folder.file("notes.txt", "text-notes");
    folder.file("archive.bin", "raw-bytes");
    let before = folder.tree();

    let service = folder.service();
    let plan = service.dry_run(&folder.work).unwrap();

    assert!(plan.dry_run);
    assert_eq!(plan.moves.as_slice().len(), 3);
    assert!(plan.moves.as_slice().iter().all(|item| !item.consent));
    assert_eq!(folder.tree(), before);
}

#[test]
fn partial_consent_apply_moves_only_approved_items_with_intact_backup() {
    let folder = RoundtripFolder::new("partial");
    folder.file("photo.jpg", "jpeg-bytes");
    folder.file("notes.txt", "text-notes");
    folder.file("archive.bin", "raw-bytes");

    let service = folder.service();
    let plan = service.dry_run(&folder.work).unwrap();
    let outcome = service.apply(&folder.work, &plan, &["photo.jpg"]).unwrap();

    assert_eq!(outcome.moved.len(), 1);
    assert!(outcome.failed.is_none());

    let tree = folder.tree();
    assert_eq!(
        tree.get("images/photo.jpg").map(String::as_str),
        Some("jpeg-bytes")
    );
    assert!(!tree.contains_key("photo.jpg"));
    assert_eq!(
        tree.get("notes.txt").map(String::as_str),
        Some("text-notes")
    );
    assert_eq!(
        tree.get("archive.bin").map(String::as_str),
        Some("raw-bytes")
    );

    let moved = &outcome.moved[0];
    let backup = folder.work.join(&moved.backup);
    let destination = folder.work.join(&moved.destination);
    assert!(backup.exists());
    assert_eq!(fs::read_to_string(backup).unwrap(), "jpeg-bytes");
    assert_eq!(fs::read_to_string(destination).unwrap(), "jpeg-bytes");
}

#[test]
fn outside_fence_path_is_refused_without_backup_or_changes() {
    let folder = RoundtripFolder::new("outside");
    let outside = folder.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let target = outside.join("secret.txt");
    fs::write(&target, "keep-me").unwrap();

    let service = folder.service();
    let err = service.dry_run(&outside).unwrap_err();
    assert!(matches!(err, OrganizeError::Plan(_)));

    let mut outside_tree = BTreeMap::new();
    walk(&outside, &outside, &mut outside_tree);
    assert_eq!(outside_tree.len(), 1);
    assert_eq!(
        outside_tree.get("secret.txt").map(String::as_str),
        Some("keep-me")
    );
}

#[test]
fn post_apply_verification_confirms_moved_files_match_approved_plan() {
    let folder = RoundtripFolder::new("verify");
    folder.file("photo.jpg", "jpeg-bytes");
    folder.file("notes.txt", "text-notes");
    let originals: HashMap<&str, &str> =
        HashMap::from([("photo.jpg", "jpeg-bytes"), ("notes.txt", "text-notes")]);

    let service = folder.service();
    let plan = service.dry_run(&folder.work).unwrap();
    let approved = ["photo.jpg", "notes.txt"];
    let outcome = service.apply(&folder.work, &plan, &approved).unwrap();

    assert_eq!(outcome.moved.len(), approved.len());
    assert!(outcome.failed.is_none());

    for moved in &outcome.moved {
        let planned = plan
            .moves
            .as_slice()
            .iter()
            .find(|item| item.source.as_str() == moved.source)
            .expect("moved item must exist in plan");
        assert_eq!(moved.destination, planned.destination.as_str());
        assert!(!folder.work.join(&moved.source).exists());

        let expected = originals[moved.source.as_str()];
        let dest_content = fs::read_to_string(folder.work.join(&moved.destination)).unwrap();
        let backup_content = fs::read_to_string(folder.work.join(&moved.backup)).unwrap();
        assert_eq!(dest_content, expected);
        assert_eq!(backup_content, expected);
    }

    // Modifying the folder after dry-run must be refused on apply.
    let folder_changed = RoundtripFolder::new("verify-changed");
    folder_changed.file("photo.jpg", "jpeg-bytes");
    let changed_service = folder_changed.service();
    let stale_plan = changed_service.dry_run(&folder_changed.work).unwrap();
    folder_changed.file("extra.txt", "unexpected");

    let err = changed_service
        .apply(&folder_changed.work, &stale_plan, &["photo.jpg"])
        .unwrap_err();
    assert!(matches!(err, OrganizeError::Apply(_)));
    assert!(folder_changed.work.join("photo.jpg").exists());
    assert!(!folder_changed.work.join("images/photo.jpg").exists());
}
