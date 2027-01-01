//! Writes the graph of one folder as `record.graph.v1`; see `ads_adapter_workspace::export`.

use std::io::{self, Write};
use std::process::ExitCode;

use ads_adapter_workspace::export::run;

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1);
    match run(args, &mut io::stdout().lock(), &mut io::stderr()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            let _ = writeln!(io::stderr(), "ads-graph-export: {reason}");
            ExitCode::FAILURE
        }
    }
}
