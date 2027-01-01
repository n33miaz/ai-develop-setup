//! The command that turns output compaction on for the sessions of one role, registers the
//! output size recorder for them, and undoes either. Without `--confirm` it is a dry run.
//! Enabling asks the scan gate and the policy of the core; recording asks the policy.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ads_contracts::{ManifestInstructionsV1, RecordUsageEventV1Role as Role};
use ads_core::gate::{AbsPath, Decision};
use ads_core::output_compaction::{OutputCompactionPolicy, ScanRecord, SettingRequest};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::compaction::{AgentSettings, Change, Hook, Plan, Receipt, Recorder};
use crate::instructions::Settings;

pub const USAGE: &str = "usage:
  enable --role R --policy F --instructions F --settings F --receipt F --scan F
         --hook P --compactor P --work-folder D... [--account-folder D]...
         [--telemetry-off NAME=VALUE]... [--confirm CODE]
  record-sizes --role R --policy F --instructions F --settings F --receipt F
         --recorder P --size-log F.sizes --work-folder D... [--account-folder D]...
         [--confirm CODE]
  undo   --receipt F [--account-folder D]... [--confirm CODE]
Every path is absolute. Without --confirm nothing is written.";

/// The options of the command line; `--work-folder`, `--account-folder` and `--telemetry-off`
/// may be repeated.
struct Options(BTreeMap<String, Vec<String>>);

impl Options {
    fn parse(args: &[String], known: &[&str]) -> Result<Self, String> {
        let mut options: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut args = args.iter();
        while let Some(name) = args.next() {
            let value = args.next().filter(|_| known.contains(&name.as_str()));
            let value = value.ok_or_else(|| USAGE.to_owned())?;
            let values = options.entry(name.clone()).or_default();
            let repeats = ["--work-folder", "--account-folder", "--telemetry-off"];
            if !values.is_empty() && !repeats.contains(&name.as_str()) {
                return Err(format!("{name} given twice"));
            }
            values.push(value.clone());
        }
        Ok(Self(options))
    }

    fn all(&self, name: &str) -> &[String] {
        self.0.get(name).map_or(&[], Vec::as_slice)
    }

    fn one(&self, name: &str) -> Result<&str, String> {
        let value = self.all(name).first().map(String::as_str);
        value.ok_or_else(|| format!("{name} is required"))
    }

    fn path(&self, name: &str) -> Result<&str, String> {
        let value = self.one(name)?;
        if !Path::new(value).is_absolute() {
            return Err(format!("{name} must be an absolute path"));
        }
        Ok(value)
    }

    fn settings(&self) -> Result<AgentSettings, String> {
        let folders = self.all("--account-folder").iter();
        let folders: Result<Vec<_>, _> = folders.map(|folder| AbsPath::parse(folder)).collect();
        let folders = folders.map_err(|_| "--account-folder must be an absolute path")?;
        AgentSettings::new(Settings::defaults(), folders).map_err(|error| error.to_string())
    }
}

/// The text to print. `Err` is a refusal or a failure: the exit code is not zero.
pub fn run(args: &[String]) -> Result<String, String> {
    let Some((verb, rest)) = args.split_first() else {
        return Err(USAGE.to_owned());
    };
    match verb.as_str() {
        "enable" => enable(rest),
        "record-sizes" => record_sizes(rest),
        "undo" => undo(rest),
        _ => Err(USAGE.to_owned()),
    }
}

fn enable(args: &[String]) -> Result<String, String> {
    let options = Options::parse(
        args,
        &[
            "--role",
            "--policy",
            "--instructions",
            "--settings",
            "--receipt",
            "--scan",
            "--hook",
            "--compactor",
            "--work-folder",
            "--account-folder",
            "--telemetry-off",
            "--confirm",
        ],
    )?;
    let settings = options.settings()?;
    let Judged {
        role,
        role_name,
        policy_file,
        policy,
        instructions_file,
        instructions,
    } = judged(&settings, &options)?;
    let settings_file = options.path("--settings")?;
    let receipt_file = options.path("--receipt")?;
    let hook_program = program(&settings, &options, "--hook")?;
    let compactor = program(&settings, &options, "--compactor")?;

    let scan_file = options.path("--scan")?;
    let record: ScanRecord = toml::from_str(&read(&settings, "--scan", scan_file)?)
        .map_err(|_| "--scan is not a complete scan record")?;
    let digest = file_sha256(Path::new(compactor)).ok_or("--compactor cannot be read")?;
    policy
        .decide_scan(&record, &digest)
        .map_err(|refusal| format!("refused by the scan gate: {refusal:?}"))?;

    let work: Vec<&str> = options
        .all("--work-folder")
        .iter()
        .map(String::as_str)
        .collect();
    let Folders {
        work: all_work,
        restricted: all_restricted,
    } = folders(&policy, role, &instructions, &work, settings_file)?;
    let all_work: Vec<&str> = all_work.iter().map(String::as_str).collect();
    let request = SettingRequest {
        role,
        settings_file,
        work_folders: &all_work,
        restricted_folders: &all_restricted,
    };

    let mut telemetry_off = BTreeMap::new();
    for pair in options.all("--telemetry-off") {
        let (name, value) = pair
            .split_once('=')
            .filter(|(name, _)| !name.is_empty())
            .ok_or("--telemetry-off takes NAME=VALUE")?;
        telemetry_off.insert(name.to_owned(), value.to_owned());
    }
    let mut hook_args = vec![
        "--role",
        role_name,
        "--policy",
        policy_file,
        "--instructions",
        instructions_file,
        "--compactor",
        compactor,
        "--compactor-sha256",
        &record.binary_sha256,
    ];
    for folder in &work {
        hook_args.extend(["--work-folder", folder]);
    }
    let hook = Hook {
        program: hook_program.to_owned(),
        args: hook_args.into_iter().map(str::to_owned).collect(),
        telemetry_off,
    };

    let plan = settings
        .plan_enable(&policy, &request, &hook)
        .map_err(|error| error.to_string())?;
    let change = Shown {
        settings_file,
        receipt_file,
        code: &[
            settings_file,
            &hex(plan.before()),
            plan.added(),
            plan.removed(),
            &record.binary_sha256,
        ],
        warning: "Deny and ask rules written for the listed commands still apply to the rewritten \
                  ones; allow rules do not cover the compactor.\n",
        done: "enabled",
    };
    finish(&settings, &options, &plan, &change)
}

fn record_sizes(args: &[String]) -> Result<String, String> {
    let options = Options::parse(
        args,
        &[
            "--role",
            "--policy",
            "--instructions",
            "--settings",
            "--receipt",
            "--recorder",
            "--size-log",
            "--work-folder",
            "--account-folder",
            "--confirm",
        ],
    )?;
    let settings = options.settings()?;
    let Judged {
        role,
        policy,
        instructions,
        ..
    } = judged(&settings, &options)?;
    let settings_file = options.path("--settings")?;
    let receipt_file = options.path("--receipt")?;
    let recorder = program(&settings, &options, "--recorder")?;
    let log = options.path("--size-log")?;

    let work: Vec<&str> = options
        .all("--work-folder")
        .iter()
        .map(String::as_str)
        .collect();
    let Folders {
        work: mut all_work,
        restricted,
    } = folders(&policy, role, &instructions, &work, settings_file)?;
    // The sizes file may not exist yet: it is judged also where its links lead.
    let found = resolved_restriction(log).ok_or("--size-log cannot be resolved")?;
    for path in [log, &found] {
        settings
            .check(Path::new(path))
            .map_err(|error| format!("--size-log refused: {error}"))?;
    }
    if !Path::new(log).parent().is_some_and(Path::is_dir) {
        return Err("--size-log must be in an existing folder".to_owned());
    }
    // What the recorder refuses on each call is refused here.
    if fs::symlink_metadata(log).is_ok_and(|target| !target.is_file()) {
        return Err("--size-log must be a regular file or not exist".to_owned());
    }
    for (name, other) in [("--receipt", receipt_file), ("--settings", settings_file)] {
        let other =
            resolved_restriction(other).ok_or_else(|| format!("{name} cannot be resolved"))?;
        // Without case, which can only refuse more.
        if other.to_lowercase() == found.to_lowercase() {
            return Err(format!("--size-log must not be the {name} file"));
        }
    }
    all_work.extend([log.to_owned(), found.clone()]);
    let all_work: Vec<&str> = all_work.iter().map(String::as_str).collect();

    let request = SettingRequest {
        role,
        settings_file,
        work_folders: &all_work,
        restricted_folders: &restricted,
    };
    // The resolved path, so that retargeting a folder link later does not move the writes.
    let recorder = Recorder {
        program: recorder.to_owned(),
        log: found,
    };
    let plan = settings
        .plan_record(&policy, &request, &recorder)
        .map_err(|error| error.to_string())?;
    let change = Shown {
        settings_file,
        receipt_file,
        code: &[
            "record-sizes",
            settings_file,
            &hex(plan.before()),
            plan.added(),
            plan.removed(),
        ],
        warning: "",
        done: "recording sizes",
    };
    finish(&settings, &options, &plan, &change)
}

/// The inputs that tell whether the sessions of the role may be touched.
struct Judged<'a> {
    role: Role,
    role_name: &'a str,
    policy_file: &'a str,
    policy: OutputCompactionPolicy,
    instructions_file: &'a str,
    instructions: ManifestInstructionsV1,
}

fn judged<'a>(settings: &AgentSettings, options: &'a Options) -> Result<Judged<'a>, String> {
    let role_name = options.one("--role")?;
    let role: Role =
        serde_json::from_value(json!(role_name)).map_err(|_| "--role is not a known role")?;
    let policy_file = options.path("--policy")?;
    let instructions_file = options.path("--instructions")?;
    let policy = OutputCompactionPolicy::from_toml(&read(settings, "--policy", policy_file)?)
        .map_err(|_| "--policy is not a complete output compaction policy")?;
    let instructions: ManifestInstructionsV1 =
        toml::from_str(&read(settings, "--instructions", instructions_file)?)
            .map_err(|_| "--instructions is not a complete instructions configuration")?;
    Ok(Judged {
        role,
        role_name,
        policy_file,
        policy,
        instructions_file,
        instructions,
    })
}

/// The folders for the policy, as written and as the disk resolves them.
struct Folders {
    work: Vec<String>,
    restricted: Vec<String>,
}

fn folders(
    policy: &OutputCompactionPolicy,
    role: Role,
    instructions: &ManifestInstructionsV1,
    work: &[&str],
    settings_file: &str,
) -> Result<Folders, String> {
    let restricted: Vec<String> = instructions
        .restricted_paths
        .as_slice()
        .iter()
        .map(|folder| folder.as_str().to_owned())
        .collect();
    // By text first, so that a restricted folder is not touched; then as the disk resolves them.
    policy
        .decide_recording(&SettingRequest {
            role,
            settings_file,
            work_folders: work,
            restricted_folders: &restricted,
        })
        .map_err(|refusal| format!("refused by the policy: {refusal:?}"))?;
    let mut all_restricted = restricted.clone();
    let mut all_work: Vec<String> = work.iter().map(|folder| (*folder).to_owned()).collect();
    if !restricted.is_empty() {
        for folder in &restricted {
            let found = resolved_restriction(folder);
            all_restricted.push(found.ok_or("a restricted folder cannot be resolved")?);
        }
        for folder in work.iter().copied().chain([settings_file]) {
            all_work.push(resolved(folder).ok_or("a work folder or --settings does not exist")?);
        }
    }
    Ok(Folders {
        work: all_work,
        restricted: all_restricted,
    })
}

/// A change to show and, once confirmed, to write.
struct Shown<'a> {
    settings_file: &'a str,
    receipt_file: &'a str,
    code: &'a [&'a str],
    warning: &'a str,
    done: &'a str,
}

/// The dry run, or with its code the write and the receipt.
fn finish(
    settings: &AgentSettings,
    options: &Options,
    plan: &Plan,
    change: &Shown<'_>,
) -> Result<String, String> {
    let Shown {
        settings_file,
        receipt_file,
        ..
    } = *change;
    let mut text = describe(plan);
    if plan.change() == Change::Unchanged {
        return Ok(text + "nothing to change\n");
    }
    let code = code(change.code);
    if !confirmed(options, &code)? {
        text += change.warning;
        return Ok(text + &dry_run(&code));
    }

    // Reserved before the write: a setting turned on has to have a way back.
    let mut receipt_out = settings
        .create_record(Path::new(receipt_file))
        .map_err(|error| format!("--receipt must be a new file in an existing folder: {error}"))?;
    // No gate decision covers removing the reservation, so it stays.
    let receipt = apply(settings, plan).map_err(|error| {
        format!(
            "{error}; check {settings_file}. The file reserved at {receipt_file} was kept and \
             holds no receipt: remove it by hand or give another --receipt"
        )
    })?;
    save(&receipt, Path::new(receipt_file), |json| {
        receipt_out.write_all(json)?;
        receipt_out.sync_all()
    })?;
    Ok(text + &format!("{}; copy at {}\n", change.done, receipt.backup.display()))
}

/// Writes the receipt of a setting that is already on. A failure says how to turn it off.
fn save(
    receipt: &Receipt,
    at: &Path,
    write: impl FnOnce(&[u8]) -> std::io::Result<()>,
) -> Result<(), String> {
    let saved = serde_json::to_string(receipt)
        .map_err(std::io::Error::from)
        .and_then(|json| write(json.as_bytes()));
    saved.map_err(|_| {
        format!(
            "enabled, but saving the receipt failed: {} may be incomplete; \
             if intact, it can still be used with undo; \
             to turn the setting off, copy {} over {}, unless that file was edited since",
            at.display(),
            receipt.backup.display(),
            receipt.file.display()
        )
    })
}

fn undo(args: &[String]) -> Result<String, String> {
    let options = Options::parse(args, &["--receipt", "--account-folder", "--confirm"])?;
    let settings = options.settings()?;
    let receipt_file = options.path("--receipt")?;
    let receipt: Receipt = serde_json::from_str(&read(&settings, "--receipt", receipt_file)?)
        .map_err(|_| "--receipt is not a receipt")?;
    let plan = settings
        .plan_undo(&receipt)
        .map_err(|error| error.to_string())?;
    let text = describe(&plan) + &format!("restores {}\n", receipt.backup.display());
    let code = code(&[
        &receipt.file.to_string_lossy(),
        &receipt.backup.to_string_lossy(),
        &hex(&receipt.after),
        &hex(&receipt.before),
    ]);
    if !confirmed(&options, &code)? {
        return Ok(text + &dry_run(&code));
    }
    apply(&settings, &plan)?;
    Ok(text + "undone\n")
}

fn apply(settings: &AgentSettings, plan: &Plan) -> Result<Receipt, String> {
    // The confirmation code was checked: it answers for the write and for the copy.
    settings
        .apply(plan, &today()?, |_| Decision::Allowed)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "nothing was written".to_owned())
}

fn describe(plan: &Plan) -> String {
    let mut text = format!("file: {}\n", plan.file().display());
    for (title, entries) in [("adds", plan.added()), ("removes", plan.removed())] {
        if !entries.is_empty() {
            let _ = writeln!(text, "{title}:\n{}", entries.trim_end());
        }
    }
    if plan.reformats() {
        text += "key order and spacing of the rest of the file change too\n";
    }
    text
}

fn dry_run(code: &str) -> String {
    format!("dry run, nothing written; to apply, repeat with --confirm {code}\n")
}

/// Ties the confirmation to the change that was shown.
fn code(parts: &[&str]) -> String {
    hex(&Sha256::digest(parts.join("\0").as_bytes()))[..12].to_owned()
}

fn confirmed(options: &Options, code: &str) -> Result<bool, String> {
    match options.all("--confirm").first() {
        None => Ok(false),
        Some(given) if given == code => Ok(true),
        Some(_) => Err("--confirm is not the code of this change; run without it".to_owned()),
    }
}

fn read(settings: &AgentSettings, option: &str, file: &str) -> Result<String, String> {
    let loaded = settings.load(Path::new(file));
    let (text, _) = loaded.map_err(|error| format!("{option} cannot be read: {error}"))?;
    Ok(text)
}

/// A program the hook can run, with a path it can quote. It is checked as written and with its
/// links followed before anything of it is read.
fn program<'a>(
    settings: &AgentSettings,
    options: &'a Options,
    name: &str,
) -> Result<&'a str, String> {
    let value = options.path(name)?;
    for path in std::iter::once(value.to_owned()).chain(resolved(value)) {
        let checked = settings.check(Path::new(&path));
        checked.map_err(|error| format!("{name} refused: {error}"))?;
    }
    let quotable = !value.contains(|c: char| c == '\'' || c.is_control());
    let path = Path::new(value);
    if !quotable || !fs::metadata(path).is_ok_and(|found| is_program(path, &found)) {
        return Err(format!("{name} is not a program file"));
    }
    Ok(value)
}

// The same test as the hook of `ads-adapter-claude` makes before it rewrites a command;
// adapters do not depend on each other.
#[cfg(unix)]
fn is_program(_: &Path, found: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    found.is_file() && found.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_program(path: &Path, found: &fs::Metadata) -> bool {
    let executable = path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("com")
    });
    let script = || {
        let mut start = [0; 2];
        fs::File::open(path).is_ok_and(|mut file| file.read_exact(&mut start).is_ok())
            && start == *b"#!"
    };
    found.is_file() && (executable || script())
}

/// SHA-256, in hex, of a regular file, read in blocks. The open one is asked, because the entry
/// may change after its path was checked.
fn file_sha256(path: &Path) -> Option<String> {
    let mut options = fs::File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // `O_NONBLOCK`: opening a pipe would wait for its other end. The number is not the same on
        // every system and processor.
        #[cfg(not(any(
            target_vendor = "apple",
            all(
                any(target_os = "linux", target_os = "android"),
                any(target_arch = "x86_64", target_arch = "aarch64")
            )
        )))]
        compile_error!("check the number of O_NONBLOCK for this target");
        let apple = cfg!(target_vendor = "apple");
        options.custom_flags(if apple { 4 } else { 0o4000 });
    }
    let file = options.read(true).open(path).ok()?;
    let found = file.metadata().ok().filter(fs::Metadata::is_file)?;
    // One byte past the size is enough to tell a file that grows from the scanned one.
    let mut file = file.take(found.len().saturating_add(1));
    let mut hasher = Sha256::new();
    let mut block = vec![0; 64 << 10];
    loop {
        match file.read(&mut block) {
            Ok(0) => break,
            Ok(read) => hasher.update(&block[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(hex(&hasher.finalize()))
}

/// The disk form of a restricted folder, which may not exist yet: the part that is there with
/// its links followed, then the rest as written. `None` when that cannot be told.
fn resolved_restriction(folder: &str) -> Option<String> {
    let mut missing = Vec::new();
    for at in Path::new(folder).ancestors() {
        match fs::symlink_metadata(at) {
            Ok(_) => {
                let mut found = PathBuf::from(resolved(at.to_str()?)?);
                found.extend(missing.iter().rev());
                return found.to_str().map(str::to_owned);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => match at.file_name() {
                Some(name) => missing.push(name),
                None if at.parent().is_some() => return None,
                None => {}
            },
            Err(_) => return None,
        }
    }
    // Not even its root is there, such as a drive not connected: the text form stands.
    Some(folder.to_owned())
}

/// With links followed, without the verbatim prefix that the core reads as a device path.
fn resolved(path: &str) -> Option<String> {
    let found: PathBuf = fs::canonicalize(path).ok()?;
    let text = found.to_str()?;
    let plain = text
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    Some(plain.unwrap_or(text).to_owned())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `AAAA-MM-DD` in UTC, which names the copy.
fn today() -> Result<String, String> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "the clock is before 1970")?
        .as_secs();
    Ok(date(seconds / 86_400))
}

/// The civil date of a day counted from 1970-01-01.
fn date(days: u64) -> String {
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests;
