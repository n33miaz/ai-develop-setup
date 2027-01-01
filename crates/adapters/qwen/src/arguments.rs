//! Reads configured arguments the way the tool's own parser does, to find the modes where no person
//! operates the terminal (`docs/tools.md`).

use std::iter::Peekable;

/// Options of version 0.35.1 that take no value, as [`option_name`] spells them.
const SWITCHES: [&str; 27] = [
    "acp",
    "bare",
    "c",
    "chatrecording",
    "continue",
    "d",
    "debug",
    "experimentalacp",
    "experimentallsp",
    "experimentalskills",
    "forksession",
    "h",
    "help",
    "includepartialmessages",
    "insecure",
    "l",
    "listextensions",
    "openailogging",
    "restoreaskuserquestion",
    "safemode",
    "screenreader",
    "telemetry",
    "telemetrylogprompts",
    "v",
    "version",
    "y",
    "yolo",
];

/// Options that take every value up to the next option.
const LISTS: [&str; 11] = [
    "adddir",
    "allowedmcpservernames",
    "allowedtools",
    "coretools",
    "disabledslashcommands",
    "disablemcpserver",
    "e",
    "excludetools",
    "extensions",
    "fallbackmodel",
    "includedirectories",
];

/// Whether `arg` is `--prompt` or `--acp`, alone or with its value attached, or a short group
/// containing `p`.
pub(crate) fn selects_headless(arg: &str) -> bool {
    if arg.starts_with("--") {
        return matches!(
            option_name(arg).as_str(),
            "prompt" | "acp" | "experimentalacp"
        );
    }
    short_group(arg).contains('p')
}

/// Whether the arguments carry a bare word and no interactive prompt option: the tool answers it as
/// a prompt and exits, or runs it as a subcommand. An option not listed above takes one value.
pub(crate) fn has_bare_prompt<'a>(args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.peekable();
    let (mut interactive, mut bare) = (false, false);
    while let Some(arg) = args.next() {
        if arg == "--" {
            bare |= args.next().is_some();
            break;
        }
        if is_value(arg) || arg.trim_start_matches('-').is_empty() {
            bare = true;
            continue;
        }
        let name = option_name(arg);
        interactive |= name == "promptinteractive" || short_group(arg).contains('i');
        skip_values(arg, &name, &mut args);
    }
    bare && !interactive
}

fn skip_values<'a>(arg: &str, name: &str, args: &mut Peekable<impl Iterator<Item = &'a str>>) {
    if LISTS.contains(&name) {
        while args.next_if(|next| is_value(next)).is_some() {}
    } else if !has_attached_value(arg) && !arg.starts_with("--no-") {
        let is_switch = SWITCHES.contains(&name);
        args.next_if(|next| match is_switch {
            true => matches!(*next, "true" | "false"),
            false => is_value(next),
        });
    }
}

/// A negative number is a value, not an option.
fn is_value(arg: &str) -> bool {
    arg.strip_prefix('-')
        .is_none_or(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
}

/// A long name without hyphens and in lower case, since the parser also accepts camel case; for a
/// short group, its last letter, the only one that can take the next argument.
fn option_name(arg: &str) -> String {
    match arg.strip_prefix("--") {
        Some(long) => {
            let name = long.split_once('=').map_or(long, |(name, _)| name);
            name.replace('-', "").to_ascii_lowercase()
        }
        None => short_group(arg).chars().last().into_iter().collect(),
    }
}

/// The letters of a short group, which end where an attached value starts; empty for any other
/// argument.
fn short_group(arg: &str) -> &str {
    let letters = arg.strip_prefix('-').unwrap_or_default();
    let end = letters.find(|c: char| !c.is_ascii_alphabetic());
    &letters[..end.unwrap_or(letters.len())]
}

fn has_attached_value(arg: &str) -> bool {
    if arg.starts_with("--") {
        return arg.contains('=');
    }
    short_group(arg).len() + 1 < arg.len()
}
