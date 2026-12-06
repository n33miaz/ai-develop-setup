use super::{
    Path,
    entry::{CheckedEntry, EntryKind},
    fs, io,
    io::Read,
};
use crate::verify::{self, PackageLimits};
use ads_contracts::RecordUpdateManifestV1;

/// Copies each file the manifest lists from `source` into `staging`. Source folders are opened
/// without following a link or junction. The copy is then checked against the manifest, which
/// refuses a file changed or swapped after the package check.
pub(crate) fn copy_package(
    manifest: &RecordUpdateManifestV1,
    source: &Path,
    staging: &Path,
    limits: PackageLimits,
) -> io::Result<()> {
    if source.parent().is_none() {
        return Err(io::Error::other("package folder cannot be a drive root"));
    }
    let mut total = 0u64;
    for item in manifest.files.as_slice() {
        let relative = item.path.as_str();
        if !verify::safe_relative_path(relative) {
            return Err(io::Error::other(format!(
                "unsafe path in manifest: {relative}"
            )));
        }
        let relative = Path::new(relative);
        let input = CheckedEntry::open(source, relative, EntryKind::File)?.read()?;
        let target = staging.join(relative);
        fs::create_dir_all(target.parent().expect("joined under staging"))?;
        let mut output = fs::File::create_new(&target)?;
        let copied = io::copy(
            &mut input.take(limits.max_file_bytes.saturating_add(1)),
            &mut output,
        )?;
        total = total.saturating_add(copied);
        if copied > limits.max_file_bytes || total > limits.max_total_bytes {
            return Err(io::Error::other(format!(
                "package size limit exceeded at: {}",
                item.path.as_str()
            )));
        }
        output.sync_all()?;
    }
    verify::verify_package(manifest, staging, limits)
        .map_err(|error| io::Error::other(format!("copied package does not match: {error}")))
}

#[cfg(test)]
#[path = "copy_tests.rs"]
mod tests;
