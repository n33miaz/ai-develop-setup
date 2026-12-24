//! Checks an extracted update package against its manifest before it is activated.

use std::{
    collections::HashSet,
    fmt, fs, io,
    io::Read,
    path::{Path, PathBuf},
};

use ads_contracts::RecordUpdateManifestV1;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

/// Ceilings that bound the work done on a package nobody has trusted yet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PackageLimits {
    pub(crate) max_file_bytes: u64,
    pub(crate) max_total_bytes: u64,
}

/// Where the keys trusted to sign manifests come from. The sources never mix: a key file beside
/// the launcher could ship inside the package it is meant to check.
#[derive(Debug, Clone)]
pub(crate) enum TrustedKeys {
    /// One key read from this file at check time.
    File(PathBuf),
    /// The release keys built into the launcher.
    Embedded(Vec<VerifyingKey>),
}

/// The keys trusted to sign manifests and where each manifest's signature sits.
#[derive(Debug, Clone)]
pub(crate) struct Trust {
    pub(crate) keys: TrustedKeys,
    /// Keys refused whatever their source.
    pub(crate) revoked: Vec<[u8; 32]>,
    /// Appended to the manifest path to name its signature file.
    pub(crate) signature_suffix: String,
}

/// Largest public key or signature file read; each holds one base64 line.
const SMALL_FILE_BYTES: u64 = 1024;

#[derive(Debug)]
pub(crate) enum VerifyError {
    UnsafePath(String),
    DuplicatePath(String),
    Missing(String),
    NotRegularFile(String),
    TooLarge(String),
    DigestMismatch(String),
    Unlisted(String),
    Io(io::Error),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsafePath(path) => write!(f, "unsafe path in manifest: {path}"),
            Self::DuplicatePath(path) => write!(f, "path listed twice in manifest: {path}"),
            Self::Missing(path) => write!(f, "file listed in manifest is missing: {path}"),
            Self::NotRegularFile(path) => write!(f, "not a regular file: {path}"),
            Self::TooLarge(path) => write!(f, "package size limit exceeded at: {path}"),
            Self::DigestMismatch(path) => write!(f, "digest does not match manifest: {path}"),
            Self::Unlisted(path) => write!(f, "file not listed in manifest: {path}"),
            Self::Io(error) => write!(f, "package read failed: {error}"),
        }
    }
}

impl std::error::Error for VerifyError {}

impl From<io::Error> for VerifyError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Confirms that `root` holds exactly the files in `manifest`, each with the listed
/// SHA-256 and within the size limits. The manifest signature is checked before this.
/// Keep the manifest and its signature outside `root`: any extra file there is refused.
pub(crate) fn verify_package(
    manifest: &RecordUpdateManifestV1,
    root: &Path,
    limits: PackageLimits,
) -> Result<(), VerifyError> {
    let root_metadata = fs::symlink_metadata(root)?;
    if !root_metadata.is_dir() || is_link(&root_metadata) {
        return Err(VerifyError::NotRegularFile(String::new()));
    }
    let mut listed = HashSet::new();
    let mut paths = Vec::new();
    for item in manifest.files.as_slice() {
        let relative = item.path.as_str();
        if !safe_relative_path(relative) {
            return Err(VerifyError::UnsafePath(relative.into()));
        }
        // Windows folds case, so two spellings would name one file.
        if !listed.insert(relative.to_ascii_lowercase()) {
            return Err(VerifyError::DuplicatePath(relative.into()));
        }
        paths.push((relative, item.sha256.as_str()));
    }

    let mut total = 0u64;
    for (relative, digest) in paths {
        let path = resolve(root, relative)?;
        let remaining = limits.max_total_bytes.saturating_sub(total);
        let file_limit = limits.max_file_bytes.min(remaining);
        let read = hash_file(&path, relative, file_limit)?;
        total = total.saturating_add(read.size);
        if total > limits.max_total_bytes {
            return Err(VerifyError::TooLarge(relative.into()));
        }
        if read.digest != digest {
            return Err(VerifyError::DigestMismatch(relative.into()));
        }
    }
    reject_unlisted(root, &listed)
}

const MANIFEST_SUFFIX: &str = ".update.json";

/// Reads the manifest, by default the file named after `root` next to it, checks its
/// signature against `trust` and runs `verify_package`. The error is the report text and
/// never quotes the content of the manifest, the signature or the key.
pub(crate) fn check_folder(
    root: &Path,
    manifest: Option<&Path>,
    limits: PackageLimits,
    trust: &Trust,
) -> Result<(), String> {
    checked_manifest(root, manifest, limits, trust).map(drop)
}

/// `check_folder` that returns the manifest the folder matched.
pub(crate) fn checked_manifest(
    root: &Path,
    manifest: Option<&Path>,
    limits: PackageLimits,
    trust: &Trust,
) -> Result<RecordUpdateManifestV1, String> {
    fs::symlink_metadata(root)
        .map_err(|error| format!("package folder cannot be read: {error}"))?;
    let path = match manifest {
        Some(path) => path.to_path_buf(),
        None => {
            let mut name = root
                .file_name()
                .ok_or("package folder has no name to find its manifest by")?
                .to_os_string();
            name.push(MANIFEST_SUFFIX);
            root.with_file_name(name)
        }
    };
    let bytes = read_capped(&path, limits.max_file_bytes, "manifest")?;
    let mut signature = path.into_os_string();
    signature.push(&trust.signature_suffix);
    // The signature covers these exact bytes, which are parsed without reading the file again.
    verify_signature(&bytes, Path::new(&signature), trust)?;
    let manifest: RecordUpdateManifestV1 = serde_json::from_slice(&bytes)
        .map_err(|_| "manifest is not a valid update manifest".to_string())?;
    verify_package(&manifest, root, limits).map_err(|error| error.to_string())?;
    Ok(manifest)
}

fn read_capped(path: &Path, cap: u64, what: &str) -> Result<Vec<u8>, String> {
    let unreadable = |error: io::Error| format!("{what} cannot be read: {error}");
    // Anything but a file is refused before opening, since opening a pipe could block.
    if !fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err(format!("{what} is not a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(unreadable)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > cap {
        return Err(format!("{what} is larger than the file size limit"));
    }
    Ok(bytes)
}

fn decode_base64<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    STANDARD.decode(text).ok()?.try_into().ok()
}

/// Decodes one Ed25519 public key written as 32 bytes in standard base64.
pub(crate) fn decode_public_key(text: &[u8]) -> Option<VerifyingKey> {
    decode_base64(text).and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
}

/// Checks the Ed25519 signature in `signature` over the exact `manifest` bytes.
fn verify_signature(manifest: &[u8], signature: &Path, trust: &Trust) -> Result<(), String> {
    let keys = match &trust.keys {
        TrustedKeys::File(path) => {
            vec![
                decode_public_key(&read_capped(path, SMALL_FILE_BYTES, "public key")?)
                    .ok_or("public key is not a base64 Ed25519 public key")?,
            ]
        }
        TrustedKeys::Embedded(keys) if keys.is_empty() => {
            return Err(
                "no release public key is embedded in the launcher; pass --public-key".into(),
            );
        }
        TrustedKeys::Embedded(keys) => keys.clone(),
    };
    if keys
        .iter()
        .any(|key| trust.revoked.contains(key.as_bytes()))
    {
        return Err("public key is revoked".into());
    }
    let signature = decode_base64(&read_capped(
        signature,
        SMALL_FILE_BYTES,
        "manifest signature",
    )?)
    .map(|bytes| Signature::from_bytes(&bytes))
    .ok_or("manifest signature is not a base64 Ed25519 signature")?;
    if keys
        .iter()
        .any(|key| key.verify_strict(manifest, &signature).is_ok())
    {
        return Ok(());
    }
    Err(match trust.keys {
        TrustedKeys::File(_) => "manifest signature does not match the public key".into(),
        TrustedKeys::Embedded(_) => {
            "manifest signature does not match any embedded release public key".into()
        }
    })
}

pub(super) fn safe_relative_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.ends_with('.')
                && !segment.ends_with(' ')
                && !segment.contains(['\\', ':'])
                && !crate::reserved_control_name(segment)
        })
}

/// Joins `relative` under `root`, refusing a link in any folder on the way.
fn resolve(root: &Path, relative: &str) -> Result<PathBuf, VerifyError> {
    let mut path = root.to_path_buf();
    let mut segments = relative.split('/').peekable();
    while let Some(segment) = segments.next() {
        path.push(segment);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(VerifyError::Missing(relative.into()));
            }
            Err(error) => return Err(error.into()),
        };
        let expected = if segments.peek().is_some() {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        if !expected || is_link(&metadata) {
            return Err(VerifyError::NotRegularFile(relative.into()));
        }
    }
    Ok(path)
}

fn is_link(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

struct FileRead {
    size: u64,
    digest: String,
}

fn hash_file(path: &Path, relative: &str, max_bytes: u64) -> Result<FileRead, VerifyError> {
    let file = fs::File::open(path)?;
    // A cap one byte past the limit tells "too large" from "exactly at the limit".
    let mut reader = file.take(max_bytes.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        size += count as u64;
        hasher.update(&buffer[..count]);
    }
    if size > max_bytes {
        return Err(VerifyError::TooLarge(relative.into()));
    }
    Ok(FileRead {
        size,
        digest: digest_text(&hasher.finalize()),
    })
}

/// A digest as the manifest writes it: `sha256:` and lowercase hex.
pub(crate) fn digest_text(digest: &[u8]) -> String {
    let mut text = String::from("sha256:");
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Walks the folders by hand, without following links, so a stray file is found.
fn reject_unlisted(root: &Path, listed: &HashSet<String>) -> Result<(), VerifyError> {
    let mut seen = HashSet::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("{prefix}{name}");
            let metadata = fs::symlink_metadata(entry.path())?;
            if is_link(&metadata) {
                return Err(VerifyError::NotRegularFile(relative));
            }
            if metadata.is_dir() {
                pending.push((entry.path(), format!("{relative}/")));
            } else if !metadata.is_file() {
                return Err(VerifyError::NotRegularFile(relative));
            } else {
                let normalized = relative.to_ascii_lowercase();
                if !listed.contains(&normalized) || !seen.insert(normalized) {
                    return Err(VerifyError::Unlisted(relative));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "verify_tests.rs"]
pub(crate) mod tests;
