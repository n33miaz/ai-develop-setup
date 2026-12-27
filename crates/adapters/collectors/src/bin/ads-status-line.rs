//! Status line command: JSON on stdin, one line on stdout, nothing when unknown.
//!
//! The tool shows a failure code and the error output, so it always succeeds in silence.

use std::io::Write;

use ads_adapter_collectors::status_line::{Settings, render};

fn main() {
    let args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned());
    let Ok(settings) = Settings::from_args(args) else {
        // Read all the same, or the tool would see a closed pipe.
        let _ = Settings::from_args([]).map(|shipped| shipped.read(std::io::stdin()));
        return;
    };
    if let Some(line) = settings
        .read(std::io::stdin())
        .and_then(|input| render(&input, &settings))
    {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
}
