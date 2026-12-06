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
        self.service_fenced(enabled, policy, Vec::new(), Vec::new())
    }

    fn service_fenced(
        &self,
        enabled: bool,
        policy: OrganizePolicy,
        product_paths: Vec<AbsPath>,
        cli_profiles: Vec<AbsPath>,
    ) -> OrganizeService {
        let home = self.base.join("fake-home");
        let gate = GatePolicy::from_toml_str(
            "",
            &HostFacts {
                user_home: home.to_str().unwrap(),
            },
        )
        .unwrap()
        .with_work_roots(vec![abs(&self.work)])
        .with_product_paths(product_paths);
        OrganizeService::new(enabled, policy, gate, cli_profiles)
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

/// A folder link to `target`: a junction on Windows, which needs no privilege, a symbolic
/// link elsewhere.
fn folder_link(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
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

#[test]
fn a_chosen_folder_that_is_a_link_gets_no_plan() {
    let folder = Folder::new("root-link");
    let outside = folder.base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "x").unwrap();
    let link = folder.work.join("docs");
    folder_link(&link, &outside);
    match folder.service(true).dry_run(&link) {
        Ok(plan) => panic!("a plan of the link target: {plan:?}"),
        Err(error) => assert!(matches!(error, OrganizeError::RootNotPhysical), "{error:?}"),
    }
}

#[test]
fn a_chosen_folder_reached_through_a_link_gets_no_plan() {
    let folder = Folder::new("path-link");
    let outside = folder.base.join("outside");
    fs::create_dir_all(outside.join("sub")).unwrap();
    fs::write(outside.join("sub").join("secret.txt"), "x").unwrap();
    folder_link(&folder.work.join("via"), &outside);
    match folder
        .service(true)
        .dry_run(&folder.work.join("via").join("sub"))
    {
        Ok(plan) => panic!("a plan of the link target: {plan:?}"),
        Err(error) => assert!(matches!(error, OrganizeError::RootNotPhysical), "{error:?}"),
    }
}

#[test]
fn a_link_inside_the_chosen_folder_is_skipped_and_not_followed() {
    let folder = Folder::new("inner-link");
    let outside = folder.base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "x").unwrap();
    folder.file("a.jpg", "jpeg");
    folder_link(&folder.work.join("elsewhere"), &outside);
    let service = folder.service(true);
    let plan = service.dry_run(&folder.work).unwrap();
    let skipped: Vec<_> = plan
        .skipped
        .as_slice()
        .iter()
        .map(|s| (s.name.as_str().to_owned(), format!("{:?}", s.reason)))
        .collect();
    assert_eq!(skipped, [("elsewhere".to_owned(), "Symlink".to_owned())]);
    assert!(!format!("{plan:?}").contains("secret"));
    let outcome = service.apply(&folder.work, &plan, &["a.jpg"]).unwrap();
    assert_eq!(outcome.moved.len(), 1);
    assert!(outside.join("secret.txt").exists());
}

/// None of these folders exists: a refusal from the fence, and not an error of the disk,
/// shows the folder was judged before anything was read.
#[test]
fn a_fenced_folder_is_refused_before_any_disk_access() {
    let folder = Folder::new("fenced");
    let profile = folder.work.join("profile-a");
    let product = folder.work.join("state");
    let service = folder.service_fenced(
        true,
        OrganizePolicy::recommended(),
        vec![abs(&product)],
        vec![abs(&profile)],
    );
    for chosen in [
        &profile,
        &profile.join("inner"),
        &folder.work.join(".claude"),
    ] {
        assert!(!chosen.exists());
        let result = service.dry_run(chosen);
        assert!(
            matches!(result, Err(OrganizeError::Plan(PlanError::RootIsCliConfig))),
            "{chosen:?}: {result:?}"
        );
    }
    let result = service.dry_run(&product);
    assert!(
        matches!(
            result,
            Err(OrganizeError::Plan(PlanError::RootProtected(_)))
        ),
        "{result:?}"
    );
    let result = service.dry_run(&folder.base.join("elsewhere"));
    assert!(
        matches!(
            result,
            Err(OrganizeError::Plan(PlanError::RootOutsideAllowedRoots))
        ),
        "{result:?}"
    );
}

#[test]
fn a_dry_run_plan_is_in_dry_run_whatever_the_policy_default() {
    let folder = Folder::new("dry-default");
    folder.file("a.jpg", "jpeg");
    let policy = OrganizePolicy::parse(
        &ads_core::organize::DEFAULT_POLICY.replace("dry_run = true", "dry_run = false"),
    )
    .unwrap();
    assert!(!policy.dry_run());
    let service = folder.service_with(true, policy);
    let plan = service.dry_run(&folder.work).unwrap();
    assert!(plan.dry_run);
    let outcome = service.apply(&folder.work, &plan, &["a.jpg"]).unwrap();
    assert_eq!(outcome.moved.len(), 1);
}

#[test]
fn a_clock_failure_keeps_its_cause() {
    let error = OrganizeError::from(ads_daemon::api::ApiError::Unavailable);
    assert!(matches!(
        error,
        OrganizeError::Clock(ads_daemon::api::ApiError::Unavailable)
    ));
    assert!(
        error
            .to_string()
            .ends_with(&ads_daemon::api::ApiError::Unavailable.to_string())
    );
}
