//! The command that turns output compaction on for the sessions of one role, and undoes it.
//! Without `--confirm` it is a dry run. Enabling asks the scan gate and the policy of the core.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ads_contracts::{ManifestInstructionsV1, RecordUsageEventV1Role as Role};
use ads_core::gate::{AbsPath, Decision};
use ads_core::output_compaction::{OutputCompactionPolicy, ScanRecord, SettingRequest};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::compaction::{AgentSettings, Change, Hook, Plan, Receipt};
use crate::instructions::Settings;

pub const USAGE: &str = "usage:
  enable --role R --policy F --instructions F --settings F --receipt F --scan F
         --hook P --compactor P --work-folder D... [--account-folder D]...
         [--telemetry-off NAME=VALUE]... [--confirm CODE]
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
    let role_name = options.one("--role")?;
    let role: Role =
        serde_json::from_value(json!(role_name)).map_err(|_| "--role is not a known role")?;
    let policy_file = options.path("--policy")?;
    let instructions_file = options.path("--instructions")?;
    let policy = OutputCompactionPolicy::from_toml(&read("--policy", policy_file)?)
        .map_err(|_| "--policy is not a complete output compaction policy")?;
    let instructions: ManifestInstructionsV1 =
        toml::from_str(&read("--instructions", instructions_file)?)
            .map_err(|_| "--instructions is not a complete instructions configuration")?;
    let settings_file = options.path("--settings")?;
    let receipt_file = options.path("--receipt")?;
    let hook_program = program(&options, "--hook")?;
    let compactor = program(&options, "--compactor")?;

    let record: ScanRecord = toml::from_str(&read("--scan", options.path("--scan")?)?)
        .map_err(|_| "--scan is not a complete scan record")?;
    let binary = fs::read(compactor).map_err(|_| "--compactor cannot be read")?;
    policy
        .decide_scan(&record, &hex(&Sha256::digest(&binary)))
        .map_err(|refusal| format!("refused by the scan gate: {refusal:?}"))?;

    let work: Vec<&str> = options
        .all("--work-folder")
        .iter()
        .map(String::as_str)
        .collect();
    let restricted: Vec<String> = instructions
        .restricted_paths
        .as_slice()
        .iter()
        .map(|folder| folder.as_str().to_owned())
        .collect();
    let request = |work_folders, restricted_folders| SettingRequest {
        role,
        settings_file,
        work_folders,
        restricted_folders,
    };
    // By text first, so that a restricted folder is not touched; then as the disk resolves them.
    let refused = |refusal| format!("refused by the policy: {refusal:?}");
    policy
        .decide_setting(&request(&work, &restricted))
        .map_err(refused)?;
    let mut all_restricted = restricted.clone();
    let mut all_work: Vec<String> = work.iter().map(|folder| (*folder).to_owned()).collect();
    if !restricted.is_empty() {
        all_restricted.extend(restricted.iter().filter_map(|folder| resolved(folder)));
        for folder in work.iter().copied().chain([settings_file]) {
            all_work.push(resolved(folder).ok_or("a work folder or --settings does not exist")?);
        }
    }
    let all_work: Vec<&str> = all_work.iter().map(String::as_str).collect();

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
    ];
    for folder in &work {
        hook_args.extend(["--work-folder", folder]);
    }
    let hook = Hook {
        program: hook_program.to_owned(),
        args: hook_args.into_iter().map(str::to_owned).collect(),
        telemetry_off,
    };

    let settings = options.settings()?;
    let plan = settings
        .plan_enable(&policy, &request(&all_work, &all_restricted), &hook)
        .map_err(|error| error.to_string())?;
    let mut text = describe(&plan);
    if plan.change() == Change::Unchanged {
        return Ok(text + "nothing to change\n");
    }
    let code = code(&[
        settings_file,
        plan.added(),
        plan.removed(),
        &record.binary_sha256,
    ]);
    if !confirmed(&options, &code)? {
        text += "Permission rules written for the listed commands do not match the rewritten ones; \
                 repeat them for the compactor.\n";
        return Ok(text + &dry_run(&code));
    }

    // Reserved before the write: a setting turned on has to have a way back.
    let mut receipt_out = fs::File::options()
        .write(true)
        .create_new(true)
        .open(receipt_file)
        .map_err(|_| "--receipt must be a new file in an existing folder")?;
    let receipt = match apply(&settings, &plan) {
        Ok(receipt) => receipt,
        Err(error) => {
            drop(receipt_out);
            // The empty file created above.
            let _ = fs::remove_file(receipt_file);
            return Err(error);
        }
    };
    let saved = serde_json::to_string(&receipt)
        .map_err(std::io::Error::from)
        .and_then(|json| receipt_out.write_all(json.as_bytes()))
        .and_then(|()| receipt_out.sync_all());
    saved.map_err(|_| {
        format!(
            "enabled, but the receipt was not saved; restore {} by hand",
            receipt.backup.display()
        )
    })?;
    Ok(text + &format!("enabled; copy at {}\n", receipt.backup.display()))
}

fn undo(args: &[String]) -> Result<String, String> {
    let options = Options::parse(args, &["--receipt", "--account-folder", "--confirm"])?;
    let receipt: Receipt = serde_json::from_str(&read("--receipt", options.path("--receipt")?)?)
        .map_err(|_| "--receipt is not a receipt")?;
    let settings = options.settings()?;
    let plan = settings
        .plan_undo(&receipt)
        .map_err(|error| error.to_string())?;
    let text = describe(&plan) + &format!("restores {}\n", receipt.backup.display());
    let code = code(&[&hex(&receipt.after), &hex(&receipt.before)]);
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

fn read(option: &str, file: &str) -> Result<String, String> {
    fs::read_to_string(file).map_err(|_| format!("{option} cannot be read"))
}

/// A program the hook can run: an existing file, with a path it can quote.
fn program<'a>(options: &'a Options, name: &str) -> Result<&'a str, String> {
    let value = options.path(name)?;
    let quotable = !value.contains(|c: char| c == '\'' || c.is_control());
    if !quotable || !Path::new(value).is_file() {
        return Err(format!("{name} is not a program file"));
    }
    Ok(value)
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
mod tests {
    use super::date;

    #[test]
    fn names_the_day_across_leap_years() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(11_016), "2000-02-29");
        assert_eq!(date(20_819), "2027-01-01");
    }
}
