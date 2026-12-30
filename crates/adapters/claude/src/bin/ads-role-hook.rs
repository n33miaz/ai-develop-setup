//! Hook command: the tool call on stdin, the answer on stdout, nothing when the call passes. The
//! exit code is always 0, so a failure of the check never blocks the tool.

use std::io::{self, Read, Write};
use std::panic;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use ads_adapter_claude::role_hook::{MAX_PAYLOAD_BYTES, Settings, Skipped, answer};
use ads_adapter_claude::role_log::{record, summarize_dir};
use ads_core::role_check::policy::{DEFAULT_POLICY, RolePolicy};

/// What is still read of a payload that is too large, so that the tool can finish writing it.
const MAX_DISCARDED_BYTES: u64 = 256 << 20;

fn main() -> ExitCode {
    panic::set_hook(Box::new(|_| {}));
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--summary") {
        return panic::catch_unwind(|| run_summary(args)).unwrap_or(ExitCode::FAILURE);
    }
    let _ = panic::catch_unwind(|| run(args));
    ExitCode::SUCCESS
}

fn run(args: Vec<std::ffi::OsString>) {
    // First of all, or the tool would see a closed pipe.
    let input = read_input();
    let result = input.and_then(|input| {
        let args: Result<Vec<_>, _> = args.into_iter().map(|arg| arg.into_string()).collect();
        let settings = Settings::from_args(args.or(Err(Skipped::Arguments))?)?;
        Ok(answer(&input, &settings)?.map(|answer| (answer, settings)))
    });
    match result {
        Ok(Some((answer, settings))) => {
            // The answer goes out first, so nothing in the log can change it.
            let _ = writeln!(io::stdout(), "{}", answer.output);
            if let Err(reason) = record(&answer, &settings) {
                let _ = writeln!(io::stderr(), "ads-role-hook: not logged: {reason:?}");
            }
        }
        Ok(None) => {}
        Err(reason) => {
            let _ = writeln!(io::stderr(), "ads-role-hook: not checked: {reason:?}");
        }
    }
}

fn run_summary(args: Vec<std::ffi::OsString>) -> ExitCode {
    let result = summary_args(args);
    match result {
        Ok(summary) => match serde_json::to_writer(io::stdout().lock(), &summary) {
            Ok(()) => {
                let _ = writeln!(io::stdout());
                ExitCode::SUCCESS
            }
            Err(_) => summary_error("output"),
        },
        Err(reason) => summary_error(reason),
    }
}

fn summary_error(reason: &str) -> ExitCode {
    let _ = writeln!(io::stderr(), "ads-role-hook: summary failed: {reason}");
    ExitCode::FAILURE
}

fn summary_args(
    args: Vec<std::ffi::OsString>,
) -> Result<ads_adapter_claude::role_log::RoleEventSummary, &'static str> {
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.into_string().map_err(|_| "arguments"))
        .collect::<Result<_, _>>()?;
    let (mut summary_seen, mut events, mut days, mut policy_path) = (false, None, None, None);
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        if flag == "--summary" {
            if summary_seen {
                return Err("arguments");
            }
            summary_seen = true;
            continue;
        }
        let value = args.next().ok_or("arguments")?;
        let slot = match flag.as_str() {
            "--events" => &mut events,
            "--days" => &mut days,
            "--policy" => &mut policy_path,
            _ => return Err("arguments"),
        };
        if slot.replace(value).is_some() {
            return Err("arguments");
        }
    }
    if !summary_seen {
        return Err("arguments");
    }
    let events = events.ok_or("arguments")?;
    let policy_text = match policy_path {
        Some(path) => {
            let path = Path::new(&path);
            if !path.is_absolute() {
                return Err("policy");
            }
            let metadata = std::fs::metadata(path).map_err(|_| "policy")?;
            if !metadata.is_file() || metadata.len() > (1 << 20) {
                return Err("policy");
            }
            std::fs::read_to_string(path).map_err(|_| "policy")?
        }
        None => DEFAULT_POLICY.to_owned(),
    };
    let policy = RolePolicy::from_toml(&policy_text).map_err(|_| "policy")?;
    let days = match days {
        Some(value) => value
            .parse::<u32>()
            .ok()
            .filter(|days| (1..=3650).contains(days))
            .ok_or("days")?,
        None => policy.events().summary_days,
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "clock")?
        .as_secs() as i64;
    summarize_dir(Path::new(&events), now, days).map_err(|_| "events")
}

fn read_input() -> Result<Vec<u8>, Skipped> {
    let mut stdin = io::stdin().lock();
    let mut input = Vec::new();
    let read = stdin
        .by_ref()
        .take(MAX_PAYLOAD_BYTES + 1)
        .read_to_end(&mut input);
    read.or(Err(Skipped::Input))?;
    if input.len() as u64 > MAX_PAYLOAD_BYTES {
        let _ = io::copy(&mut stdin.take(MAX_DISCARDED_BYTES), &mut io::sink());
        return Err(Skipped::Input);
    }
    Ok(input)
}
