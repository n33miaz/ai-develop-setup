//! Status line command: JSON on stdin, one line on stdout, nothing when unknown.

use std::io::{Read, Write};
use std::process::ExitCode;

use ads_adapter_collectors::status_line::{Settings, render};

const MAX_INPUT_BYTES: u64 = 1 << 20;

fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned());
    let settings = match Settings::from_args(args) {
        Ok(settings) => settings,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "ads-status-line: {error}");
            return ExitCode::from(2);
        }
    };
    let mut input = Vec::new();
    let read = std::io::stdin()
        .take(MAX_INPUT_BYTES)
        .read_to_end(&mut input);
    if read.is_ok()
        && let Some(line) = render(&input, &settings)
    {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
    ExitCode::SUCCESS
}
