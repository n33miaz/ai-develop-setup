use super::*;
use crate::gate::{spellings, workdir_spellings};

#[test]
fn a_refused_product_path_is_reported_with_its_text() {
    let message = spellings(Path::new("relative-product-path")).unwrap_err();
    assert!(message.contains("relative-product-path"), "{message}");
    let message = workdir_spellings(Path::new("relative-work-path")).unwrap_err();
    assert!(message.contains("relative-work-path"), "{message}");
}

#[cfg(windows)]
#[test]
fn a_network_share_is_refused_as_a_product_path() {
    let message = spellings(Path::new(r"\\?\UNC\localhost\share\audit.db")).unwrap_err();
    assert!(message.contains("network share"), "{message}");
    let root = fixture();
    let extended = root.canonicalize().unwrap().join("audit.db");
    assert!(
        extended.to_str().unwrap().starts_with(r"\\?\"),
        "{extended:?}"
    );
    let plain = spellings(&extended);
    assert!(plain.is_ok(), "{plain:?}");
    let kept = plain.unwrap();
    assert!(!kept.is_empty());
    assert!(
        kept.iter()
            .all(|path| !path.to_string().starts_with(r"\\?\"))
    );
}

#[test]
fn a_link_with_a_missing_target_is_refused_for_product_paths_and_kept_for_work_folders() {
    let root = fixture();
    let work = root.join("work");
    let target = work.join("gone");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&target).unwrap();
    let link = work.join("bridge");
    link_folder(&link, &target);
    fs::remove_dir(&target).unwrap();
    let path = link.join("audit.db");

    let refused = spellings(&path).unwrap_err();
    assert!(refused.contains("link target is missing"), "{refused}");
    let kept = workdir_spellings(&path).unwrap();
    assert!(kept.len() >= 2, "{kept:?}");

    unlink_folder(&link);
}
