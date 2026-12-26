//! Hook command: the tool call on stdin, the answer on stdout, nothing when the command stays as
//! it is. The exit code is always 0, because the tool blocks the command on others.

use std::io::{self, Read, Write};
use std::panic;
use std::process::ExitCode;

use ads_adapter_claude::compaction_hook::{MAX_BYTES, Settings, Unchanged, answer};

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
        answer(
            &input,
            &Settings::from_args(args.or(Err(Unchanged::Arguments))?)?,
        )
    });
    let _ = match result {
        Ok(answer) => writeln!(io::stdout(), "{answer}"),
        Err(reason) => writeln!(io::stderr(), "ads-compaction-hook: unchanged: {reason:?}"),
    };
}

fn read_input() -> Result<Vec<u8>, Unchanged> {
    let mut stdin = io::stdin().lock();
    let mut input = Vec::new();
    let read = stdin.by_ref().take(MAX_BYTES + 1).read_to_end(&mut input);
    read.or(Err(Unchanged::Input))?;
    if input.len() as u64 > MAX_BYTES {
        let _ = io::copy(&mut stdin.take(MAX_DISCARDED_BYTES), &mut io::sink());
        return Err(Unchanged::Input);
    }
    Ok(input)
}
