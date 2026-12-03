use super::*;
use crate::supervisor::tests::TestDir;
use std::{cell::RefCell, ops::Deref, rc::Rc};

/// Only entries recorded during setup are eligible for cleanup, even on a panic.
pub(super) struct Workspace {
    path: PathBuf,
    cleanup: RefCell<UninstallPlan>,
}

impl Deref for Workspace {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

pub(super) fn base() -> Rc<Workspace> {
    let dir = TestDir::new();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target")
        .join(dir.0.file_name().unwrap());
    let mut cleanup = UninstallPlan {
        root: path.clone(),
        ..Default::default()
    };
    cleanup.dirs.insert(path.clone());
    #[cfg(windows)]
    cleanup.pin().unwrap();
    Rc::new(Workspace {
        path,
        cleanup: RefCell::new(cleanup),
    })
}

pub(super) struct TestRoot {
    root: ProductRoot,
    workspace: Rc<Workspace>,
}

impl Deref for TestRoot {
    type Target = ProductRoot;
    fn deref(&self) -> &ProductRoot {
        &self.root
    }
}

pub(super) fn root_in(workspace: &Rc<Workspace>) -> TestRoot {
    TestRoot {
        root: layout().root_in(workspace, &[]).unwrap(),
        workspace: workspace.clone(),
    }
}

impl TestRoot {
    pub(super) fn install_version(
        &self,
        version: &str,
        populate: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        self.root.install_version(version, populate)?;
        if let Ok(plan) = self.root.plan_uninstall() {
            let mut cleanup = self.workspace.cleanup.borrow_mut();
            cleanup.files.extend(plan.files);
            cleanup.dirs.extend(plan.dirs);
            #[cfg(windows)]
            cleanup.identities.extend(plan.identities);
        }
        Ok(())
    }
}

impl Workspace {
    #[cfg(windows)]
    pub(super) fn write_neighbor(&self, relative: &str, text: &str) {
        let mut plan = self.cleanup.borrow_mut();
        let path = self.path.join(relative);
        let parent = path.parent().unwrap();
        if parent != self.path {
            fs::create_dir(parent).unwrap();
            plan.dirs.insert(parent.to_owned());
            plan.identities
                .insert(parent.to_owned(), removal::Identity::open(parent).unwrap());
        }
        let mut file = fs::File::create_new(&path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        plan.identities
            .insert(path.clone(), removal::Identity::open(&path).unwrap());
        plan.files.insert(path, digest(text.as_bytes()).unwrap());
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let plan = self.cleanup.get_mut();
        // A test may already have uninstalled or moved one of these entries.
        plan.files.retain(|p, _| exists(p).unwrap_or(true));
        plan.dirs.retain(|p| exists(p).unwrap_or(true));
        // A test may leave unrecorded or altered entries on purpose. Remove each recorded
        // entry on its own, so one preserved entry keeps only itself and its ancestors.
        let mut preserved = None;
        let files: Vec<_> = std::mem::take(&mut plan.files).into_iter().collect();
        let dirs: Vec<_> = std::mem::take(&mut plan.dirs).into_iter().rev().collect();
        let entries = files
            .into_iter()
            .map(|(path, hash)| (path, Some(hash)))
            .chain(dirs.into_iter().map(|path| (path, None)));
        for (path, hash) in entries {
            if let Err(error) = remove_recorded(plan, &path, hash) {
                preserved.get_or_insert(error);
            }
        }
        if let Some(error) = preserved {
            eprintln!(
                "preserved installer test workspace {:?}: {error}",
                self.path
            );
        }
    }
}

/// Removes one recorded entry only if it is still the pinned object (and, for a file,
/// has the recorded hash); a folder only if it is empty.
#[cfg(windows)]
fn remove_recorded(
    plan: &mut UninstallPlan,
    path: &Path,
    hash: Option<[u8; 32]>,
) -> io::Result<()> {
    let identity = plan
        .identities
        .remove(path)
        .ok_or_else(|| io::Error::other("entry was never pinned"))?;
    let parent = path.parent().ok_or_else(|| io::Error::other("no parent"))?;
    let mut single = UninstallPlan {
        root: parent.to_owned(),
        ..Default::default()
    };
    single
        .identities
        .insert(parent.to_owned(), removal::Identity::open(parent)?);
    single.identities.insert(path.to_owned(), identity);
    match hash {
        Some(hash) => {
            single.files.insert(path.to_owned(), hash);
        }
        None => {
            single.dirs.insert(path.to_owned());
        }
    }
    single.remove()
}

#[cfg(unix)]
fn remove_recorded(_: &mut UninstallPlan, _: &Path, _: Option<[u8; 32]>) -> io::Result<()> {
    Err(unlink_unsupported())
}

#[cfg(windows)]
#[test]
fn unwinding_cleans_recorded_entries_and_keeps_an_unrecorded_neighbor() {
    for keep_neighbor in [false, true] {
        let workspace = base();
        let path = workspace.path.clone();
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let root = root_in(&workspace);
                root.install_version("1", |_| Ok(())).unwrap();
                workspace.write_neighbor("recorded", "known");
                if keep_neighbor {
                    write(&workspace.join("keep"), "unrecorded");
                }
                panic!("exercise fixture unwinding");
            }))
            .is_err()
        );
        assert!(!path.join("recorded").exists());
        assert!(!path.join(layout().product_dir_name).exists());
        assert_eq!(path.exists(), keep_neighbor);
        if keep_neighbor {
            assert_eq!(fs::read(path.join("keep")).unwrap(), b"unrecorded");
        }
    }
}
