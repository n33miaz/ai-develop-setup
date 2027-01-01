use std::env;
use std::ffi::OsString;
use std::process::ExitCode;

use ads_memory_cli::{commands, hook, hooks_print, spool};

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let name = args.next();
    let args: Vec<OsString> = args.collect();
    match name.as_ref().and_then(|name| name.to_str()) {
        Some("hook") => hook::shielded(|| hook::run(&args)),
        Some("spool") => spool::run(&args),
        Some("hooks-print") => hooks_print::run(&args),
        Some("hooks") if args.first().is_some_and(|arg| arg == "print") => {
            hooks_print::run(&args[1..])
        }
        Some("search") => commands::run(commands::search::answer, &args),
        Some("export") => commands::run(commands::export::answer, &args),
        Some("delete") => commands::run(commands::delete::answer, &args),
        Some("prune") => commands::run(commands::prune::answer, &args),
        Some("backup") => commands::run(commands::backup::answer, &args),
        Some("restore") => commands::run(commands::restore::answer, &args),
        Some("health") => commands::run(commands::health::answer, &args),
        Some("recovery-code") => commands::run(commands::recovery_code::answer, &args),
        Some("import") => commands::import::run(&args),
        _ => ads_memory_cli::usage(),
    }
}
