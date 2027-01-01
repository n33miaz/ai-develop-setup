//! Whether a command may run twice with the effect of running once. Options are on closed lists,
//! by their whole name: one that may write, runs another program or is not known is refused.

use crate::output_compaction::Command;

/// The long options of `git log` and `git diff` that only choose what is read and how it is shown.
const HISTORY_OPTIONS: &[&str] = &[
    "--abbrev",
    "--abbrev-commit",
    "--after",
    "--all",
    "--all-match",
    "--ancestry-path",
    "--author",
    "--author-date-order",
    "--before",
    "--binary",
    "--boundary",
    "--branches",
    "--cached",
    "--cc",
    "--check",
    "--cherry",
    "--cherry-mark",
    "--cherry-pick",
    "--color",
    "--color-moved",
    "--color-words",
    "--committer",
    "--compact-summary",
    "--date",
    "--date-order",
    "--decorate",
    "--decorate-refs",
    "--decorate-refs-exclude",
    "--diff-algorithm",
    "--diff-filter",
    "--dirstat",
    "--exclude",
    "--exit-code",
    "--extended-regexp",
    "--find-copies",
    "--find-copies-harder",
    "--find-renames",
    "--first-parent",
    "--fixed-strings",
    "--follow",
    "--format",
    "--full-history",
    "--full-index",
    "--function-context",
    "--glob",
    "--graph",
    "--grep",
    "--histogram",
    "--ignore-all-space",
    "--ignore-blank-lines",
    "--ignore-cr-at-eol",
    "--ignore-space-at-eol",
    "--ignore-space-change",
    "--ignore-submodules",
    "--inter-hunk-context",
    "--invert-grep",
    "--left-only",
    "--left-right",
    "--max-count",
    "--max-parents",
    "--merge-base",
    "--merges",
    "--min-parents",
    "--minimal",
    "--name-only",
    "--name-status",
    "--no-abbrev",
    "--no-abbrev-commit",
    "--no-color",
    "--no-color-moved",
    "--no-decorate",
    "--no-ext-diff",
    "--no-index",
    "--no-merges",
    "--no-notes",
    "--no-patch",
    "--no-renames",
    "--no-show-signature",
    "--no-textconv",
    "--not",
    "--notes",
    "--numstat",
    "--oneline",
    "--parents",
    "--patch",
    "--patch-with-raw",
    "--patch-with-stat",
    "--patience",
    "--perl-regexp",
    "--pickaxe-all",
    "--pickaxe-regex",
    "--pretty",
    "--quiet",
    "--raw",
    "--reflog",
    "--regexp-ignore-case",
    "--relative",
    "--relative-date",
    "--remotes",
    "--reverse",
    "--right-only",
    "--root",
    "--shortstat",
    "--show-pulls",
    "--simplify-by-decoration",
    "--simplify-merges",
    "--since",
    "--skip",
    "--source",
    "--sparse",
    "--staged",
    "--stat",
    "--submodule",
    "--summary",
    "--tags",
    "--text",
    "--topo-order",
    "--unified",
    "--until",
    "--walk-reflogs",
    "--word-diff",
    "--word-diff-regex",
];

const STATUS_OPTIONS: &[&str] = &[
    "--ahead-behind",
    "--branch",
    "--column",
    "--find-renames",
    "--ignore-submodules",
    "--ignored",
    "--long",
    "--no-ahead-behind",
    "--no-column",
    "--no-renames",
    "--null",
    "--porcelain",
    "--renames",
    "--short",
    "--show-stash",
    "--untracked-files",
    "--verbose",
];

/// The short options of one command; the rest of a group after one of `valued` is its value.
struct Letters {
    plain: &'static str,
    valued: &'static str,
}

const HISTORY_LETTERS: Letters = Letters {
    plain: "0123456789DEFPRWabcgimpqrstuwz",
    valued: "BCGILMOSUXln",
};

const STATUS_LETTERS: Letters = Letters {
    plain: "bsvz",
    valued: "Mu",
};

/// Git takes `+` or `-` between `%` and the name of a placeholder.
const SIGNATURE_PLACEHOLDERS: [&str; 3] = ["%G", "%+G", "%-G"];

/// Standard input, or a path into the devices or processes of the system.
fn is_stream(arg: &str) -> bool {
    let mut parts = arg.split('/');
    arg == "-"
        || arg != "/dev/null"
            && (arg.starts_with('/') || arg.starts_with(".."))
            && parts.any(|part| part == "dev" || part == "proc")
}

/// `command` is `None` for `git diff`.
pub(crate) fn is_repeatable(command: Option<Command>, args: &[&str]) -> bool {
    let (names, letters) = match command {
        // No option of `ls` writes a file or runs a program.
        Some(Command::Ls) => return true,
        Some(Command::GitStatus) => (STATUS_OPTIONS, STATUS_LETTERS),
        Some(Command::GitLog) | None => (HISTORY_OPTIONS, HISTORY_LETTERS),
    };
    let mut only_paths = false;
    args.iter().all(|arg| {
        if *arg == "--" {
            only_paths = true;
            return true;
        }
        // `%G` in a format runs the program that checks signatures.
        if SIGNATURE_PLACEHOLDERS.iter().any(|mark| arg.contains(mark)) {
            return false;
        }
        // What `git diff` reads from a stream is gone when it reads again.
        if command.is_none() && is_stream(arg) {
            return false;
        }
        // Also after `--`, which git may take as the value of the option before it. No short
        // option writes, so there a single dash may start a path.
        if arg.starts_with("--") {
            let name = arg.split_once('=').map_or(*arg, |(name, _)| name);
            return names.contains(&name);
        }
        only_paths
            || arg
                .strip_prefix('-')
                .is_none_or(|group| letters.allow(group))
    })
}

impl Letters {
    fn allow(&self, group: &str) -> bool {
        group
            .chars()
            .take_while(|letter| !self.valued.contains(*letter))
            .all(|letter| self.plain.contains(letter))
    }
}
