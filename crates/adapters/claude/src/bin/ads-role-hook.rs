//! Hook command: the tool call on stdin, the answer on stdout, nothing when the call passes. The
//! exit code is always 0, so a failure of the check never blocks the tool.

use std::io::{self, Read, Write};
use std::panic;
use std::process::ExitCode;

use ads_adapter_claude::role_hook::{MAX_PAYLOAD_BYTES, Settings, Skipped, answer};
use ads_adapter_claude::role_log::record;

/// What is still read of a payload that is too large, so that the tool can finish writing it.
const MAX_DISCARDED_BYTES: u64 = 256 << 20;

fn main() -> ExitCode {
    panic::set_hook(Box::new(|_| {}));
    let _ = panic::catch_unwind(run);
    ExitCode::SUCCESS
}

fn run() {
    // First of all, or the tool would see a closed pipe.
    let input = read_input();
    let result = input.and_then(|input| {
        let args: Result<Vec<_>, _> = std::env::args_os()
            .skip(1)
            .map(|arg| arg.into_string())
            .collect();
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
