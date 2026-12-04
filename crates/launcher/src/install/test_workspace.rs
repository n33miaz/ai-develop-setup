use super::*;
use crate::supervisor::tests::TestDir;
use std::{ops::Deref, rc::Rc};

const OWNED_PREFIX: &str = "launcher-test-";
const CLEANUP_MAX_DEPTH: usize = 64;

/// A test-owned folder under the repository `target`, emptied and removed when the last user drops it.
pub(super) struct Workspace {
    path: PathBuf,
}

impl Deref for Workspace {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

fn repository_target() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target")
}

pub(super) fn base() -> Rc<Workspace> {
    let dir = TestDir::new();
    Rc::new(Workspace {
        path: repository_target().join(dir.0.file_name().unwrap()),
    })
}

pub(super) struct TestRoot {
    root: ProductRoot,
    _workspace: Rc<Workspace>,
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
        _workspace: workspace.clone(),
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // A panic here would abort an unwinding test, so a refusal is only reported.
        if let Err(error) = owned(&self.path).and_then(|()| empty(&self.path, &self.path, 0)) {
            eprintln!("kept installer test workspace {:?}: {error}", self.path);
            return;
        }
        if let Err(error) = fs::remove_dir(&self.path) {
            eprintln!("kept installer test workspace {:?}: {error}", self.path);
        }
    }
}

/// Only a plain folder created by `base`: directly in the repository `target`, with the test prefix.
fn owned(path: &Path) -> io::Result<()> {
    let target = fs::canonicalize(repository_target())?;
    let parent = fs::canonicalize(path.parent().ok_or_else(|| io::Error::other("no parent"))?)?;
    let named = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(OWNED_PREFIX));
    if parent != target || !named || !is_plain_dir(&fs::symlink_metadata(path)?) {
        return Err(io::Error::other("not a test-owned workspace"));
    }
    Ok(())
}

/// Removes every entry under `dir` one at a time; a link is removed itself, never followed.
fn empty(dir: &Path, top: &Path, depth: usize) -> io::Result<()> {
    if depth > CLEANUP_MAX_DEPTH {
        return Err(io::Error::other("workspace deeper than the cleanup limit"));
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path == top || !path.starts_with(top) {
            return Err(io::Error::other("entry outside the workspace"));
        }
        let meta = fs::symlink_metadata(&path)?;
        if is_plain_dir(&meta) {
            empty(&path, top, depth + 1)?;
            fs::remove_dir(&path)?;
        } else if is_directory_link(&meta) {
            fs::remove_dir(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_directory_link(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::FileTypeExt;
    meta.file_type().is_symlink_dir() || (meta.is_dir() && is_reparse(meta))
}

#[cfg(not(windows))]
fn is_directory_link(_: &fs::Metadata) -> bool {
    false
}

#[test]
fn unwinding_removes_the_workspace_and_keeps_a_linked_outside_folder() {
    let outside = base();
    write(&outside.join("keep"), "mine");
    let workspace = base();
    let path = workspace.to_path_buf();
    let target = outside.to_path_buf();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let root = root_in(&workspace);
            root.install_version("1", |dir| fs::write(dir.join("bin"), "installed"))
                .unwrap();
            write(&workspace.join("notes/unrecorded"), "written by the test");
            folder_link(&workspace.join("link"), &target);
            panic!("exercise fixture unwinding");
        }))
        .is_err()
    );
    assert!(!path.exists());
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"mine");
}

#[test]
fn a_folder_not_created_by_the_fixture_is_kept() {
    let base = base();
    for name in ["victim", "launcher-test-nested"] {
        let path = base.join(name);
        write(&path.join("keep"), "mine");
        drop(Workspace { path: path.clone() });
        assert_eq!(fs::read(path.join("keep")).unwrap(), b"mine");
    }
}
