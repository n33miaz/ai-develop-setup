//! `record`: hook command, the finished tool call on stdin, nothing on stdout, exit code always 0,
//! because the tool reads other codes as a complaint. `report`: the comparison on stdout.

use std::io::{self, Read, Write};
use std::process::ExitCode;

use ads_adapter_claude::output_size::{Failure, MAX_PAYLOAD_BYTES, Recorder, report};

fn main() -> ExitCode {
    let mut args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().unwrap_or_default());
    match args.next().as_deref() {
        Some("record") => {
            if let Err(reason) = record(args) {
                let _ = writeln!(io::stderr(), "ads-output-size: not recorded: {reason:?}");
            }
            ExitCode::SUCCESS
        }
        Some("report") => match report(args) {
            Ok(found) => {
                let _ = writeln!(io::stdout(), "{found}");
                ExitCode::SUCCESS
            }
            Err(reason) => failed(reason),
        },
        _ => failed(Failure::Arguments),
    }
}

fn failed(reason: Failure) -> ExitCode {
    let _ = writeln!(io::stderr(), "ads-output-size: {reason:?}");
    ExitCode::FAILURE
}

fn record(args: impl Iterator<Item = String>) -> Result<(), Failure> {
    // Read before anything can fail, or the tool would see a closed pipe.
    let mut stdin = io::stdin().lock();
    let mut input = Vec::new();
    let read = stdin
        .by_ref()
        .take(MAX_PAYLOAD_BYTES + 1)
        .read_to_end(&mut input);
    read.or(Err(Failure::Input))?;
    if input.len() as u64 > MAX_PAYLOAD_BYTES {
        let _ = io::copy(&mut stdin, &mut io::sink());
        return Err(Failure::Input);
    }
    Recorder::from_args(args)?.record(&input)
}
