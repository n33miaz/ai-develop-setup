//! Turns output compaction on or off for one role; see `ads_adapter_fs::compaction_command`.

use std::io::{self, Write};
use std::process::ExitCode;

use ads_adapter_fs::compaction_command::{USAGE, run};

fn main() -> ExitCode {
    let args: Result<Vec<_>, _> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect();
    let result = args
        .map_err(|_| USAGE.to_owned())
        .and_then(|args| run(&args));
    match result {
        Ok(text) => {
            let _ = write!(io::stdout(), "{text}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            let _ = writeln!(io::stderr(), "ads-compaction-setting: {reason}");
            ExitCode::FAILURE
        }
    }
}
