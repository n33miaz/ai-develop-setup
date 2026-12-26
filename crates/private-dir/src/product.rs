//! The rule for the root folder of the product, shared by whoever installs there and whoever
//! names a file in it.

use std::{
    env,
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf, Prefix},
};

/// Accepts only an absolute, normalized path that ends in the product folder `name` and is
/// neither a drive root, nor a protected folder (such as the user profile), nor an ancestor of
/// one. The answer has only the separators of the system.
pub fn product_root(path: &Path, name: &str, protected: &[PathBuf]) -> io::Result<PathBuf> {
    let refuse = |why: &str| Err(io::Error::other(format!("refused product root: {why}")));
    if path.as_os_str().is_empty() {
        return refuse("empty");
    }
    if !path.is_absolute() {
        return refuse("not absolute");
    }
    let mut normals = 0;
    for component in path.components() {
        match component {
            Component::Normal(_) => normals += 1,
            Component::ParentDir | Component::CurDir => return refuse("not normalized"),
            _ => {}
        }
    }
    // A drive or filesystem root has no normal component; the product folder plus its parent make two.
    if normals < 2 || path.parent().is_none() {
        return refuse("too close to the filesystem root");
    }
    let last = path.file_name().and_then(|name| name.to_str());
    if !last.is_some_and(|last| same_name(last, name)) {
        return refuse("not the product folder name");
    }
    if protected.iter().any(|guard| starts_with(guard, path)) {
        return refuse("is or contains a protected folder");
    }
    Ok(path.components().collect())
}

/// Folders no product root may equal or contain; `data` is the local data folder of the user.
pub fn protected_folders(data: Option<PathBuf>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for name in ["USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA"] {
        if let Some(value) = env::var_os(name).filter(|value| !value.is_empty()) {
            folders.push(PathBuf::from(value));
        }
    }
    folders.extend(data);
    folders
}

/// Whether two names are the same entry of a folder.
pub fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Component-wise prefix test, case-insensitive on Windows. The two ways to write a volume there,
/// with and without `\\?\`, are the same one.
pub fn starts_with(path: &Path, prefix: &Path) -> bool {
    let mut path = path.components();
    prefix.components().all(|want| {
        path.next().is_some_and(|got| {
            if let (Component::Prefix(got), Component::Prefix(want)) = (got, want) {
                return same_volume(got.kind(), want.kind());
            }
            same_text(got.as_os_str(), want.as_os_str())
        })
    })
}

fn same_text(a: &OsStr, b: &OsStr) -> bool {
    same_name(&a.to_string_lossy(), &b.to_string_lossy())
}

fn same_volume(a: Prefix<'_>, b: Prefix<'_>) -> bool {
    use Prefix::{DeviceNS, Disk, UNC, Verbatim, VerbatimDisk, VerbatimUNC};
    match (a, b) {
        (Disk(a) | VerbatimDisk(a), Disk(b) | VerbatimDisk(b)) => a.eq_ignore_ascii_case(&b),
        (UNC(a, x) | VerbatimUNC(a, x), UNC(b, y) | VerbatimUNC(b, y)) => {
            same_text(a, b) && same_text(x, y)
        }
        (Verbatim(a), Verbatim(b)) | (DeviceNS(a), DeviceNS(b)) => same_text(a, b),
        _ => false,
    }
}

/// Data folders, and whether the product may be in each. Everyone who applies the rule runs
/// this list. `base` is an absolute, normalized folder.
#[cfg(any(test, feature = "test-support"))]
pub fn data_folder_cases(base: &Path) -> Vec<(PathBuf, bool)> {
    let volume = base.ancestors().last().unwrap_or(base);
    let mut cases = vec![
        (base.to_path_buf(), true),
        (base.join("data folder"), true),
        (PathBuf::new(), false),
        (PathBuf::from("data"), false),
        (PathBuf::from("./data"), false),
        (volume.to_path_buf(), false),
        (base.join(".."), false),
        (base.join("x").join("..").join("data"), false),
    ];
    if cfg!(windows) {
        let slashes = base.to_string_lossy().replace('\\', "/");
        cases.push((PathBuf::from(slashes).join("data folder"), true));
        cases.push((PathBuf::from(r"\data"), false));
        cases.push((PathBuf::from("C:data"), false));
    }
    cases
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_protected_folder_is_found_in_either_spelling_of_its_volume() {
        for (plain, long) in [
            (r"C:\Data", r"\\?\c:\data"),
            (r"\\Server\Share\Data", r"\\?\UNC\server\share\data"),
        ] {
            for (product, protected) in [(plain, long), (long, plain), (plain, plain), (long, long)]
            {
                let product = Path::new(product).join("product");
                let guards = [Path::new(protected).join("product").join("user")];
                let found = product_root(&product, "product", &guards);
                assert!(found.is_err(), "{product:?} {guards:?}");
            }
        }
    }

    #[test]
    fn a_protected_folder_of_another_volume_does_not_count() {
        for (product, protected) in [
            (r"C:\Data\product", r"\\?\D:\Data\product\user"),
            (r"\\?\C:\Data\product", r"D:\Data\product\user"),
            (
                r"\\a\share\Data\product",
                r"\\?\UNC\b\share\Data\product\user",
            ),
            (
                r"\\a\share\Data\product",
                r"\\?\UNC\a\other\Data\product\user",
            ),
            (r"C:\Data\product", r"\\C\Data\product\user"),
        ] {
            let found = product_root(Path::new(product), "product", &[protected.into()]);
            assert!(found.is_ok(), "{product} {protected}");
        }
    }
}
