//! Random input for the path parser of the gate. The oracle resolves the text the way a file
//! system would and shares no code with the parser. Paths are synthetic; nothing is touched.
//!
//! `PROPTEST_CASES` sets the cases of each property (default 256). A failure prints the smallest
//! input: keep it as a plain `#[test]` below. Nothing is written to disk.

use ads_core::gate::{AbsPath, PathError, PathStyle, TargetPath};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

fn config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Names with a meaning for the parser or for a file system, valid and hostile.
const NAMES: &[&str] = &[
    "work",
    "Proj",
    "src",
    "a.txt",
    "stra\u{df}e",
    "\u{212a}",
    "v~1x",
    ".",
    "..",
    "...",
    ".. ",
    " ..",
    "a.",
    "a ",
    " ",
    "~",
    "PROGRA~1",
    "nul",
    "COM1.txt",
    "LPT\u{b9}",
    "a:b",
    "::$DATA",
    "$HOME",
    "%TEMP%",
    "*",
    "*.o",
    "a?",
    "a|b",
    "a\nb",
];

const STARTS: &[&str] = &[
    "C:\\",
    "c:/",
    "D:\\",
    "/",
    "",
    "C:",
    "\\",
    "\\\\",
    "//",
    "\\\\?",
    "//.",
    "\\\\?\\",
    "\\\\?\\C:\\",
    "\\\\.\\",
    "//?/",
    "\\??\\",
];

const WINDOWS_STARTS: &[&str] = &["C:\\", "c:/", "D:\\", "z:\\.\\"];

const SEPARATORS: &[&str] = &["/", "\\", "//", "\\\\", "/./", "\\.\\"];

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => select(NAMES).prop_map(str::to_owned),
        3 => "[a-zA-Z0-9_-]{1,8}",
        1 => "[ -~]{1,6}",
        1 => any::<String>(),
    ]
}

/// A name every style accepts, so that the hostile part of a case is the one under test.
fn plain_name() -> impl Strategy<Value = String> {
    "[a-z]{4,8}(\\.[a-z]{1,3})?"
}

fn relative() -> impl Strategy<Value = String> {
    vec((select(SEPARATORS), name()), 0..6).prop_map(|parts| {
        parts
            .into_iter()
            .flat_map(|(separator, name)| [separator.to_owned(), name])
            .collect()
    })
}

/// Mostly acceptable, with separators both styles take: one hostile name decides the answer.
fn mostly_plain_relative() -> impl Strategy<Value = String> {
    let name = prop_oneof![
        4 => plain_name(),
        1 => Just("..".to_owned()),
        1 => select(NAMES).prop_map(str::to_owned),
    ];
    vec((select(&["/", "//", "/./"][..]), name), 0..5).prop_map(|parts| {
        parts
            .into_iter()
            .fold(String::new(), |path, (separator, name)| {
                path + separator + &name
            })
    })
}

fn path_from(starts: &'static [&'static str]) -> impl Strategy<Value = String> {
    (select(starts), name(), relative())
        .prop_map(|(start, first, rest)| start.to_owned() + &first + &rest)
}

fn any_path() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => path_from(STARTS),
        2 => path_from(WINDOWS_STARTS),
        2 => select(STARTS).prop_map(str::to_owned),
        1 => any::<String>(),
    ]
}

fn plain_path() -> impl Strategy<Value = String> {
    (select(&["C:", ""][..]), vec(plain_name(), 1..5)).prop_map(|(drive, names)| {
        let separator = if drive.is_empty() { "/" } else { "\\" };
        names
            .iter()
            .fold(drive.to_owned(), |path, name| path + separator + name)
    })
}

/// Where the text leads once the file system applies `..` and, on Windows, drops the stream
/// name and the trailing dots and spaces. The first item is the drive (empty on POSIX).
fn resolve(text: &str) -> Vec<String> {
    let windows = !text.starts_with('/');
    let (drive, rest) = text.split_at(if windows { 2 } else { 0 });
    let mut place = vec![drive.to_ascii_uppercase()];
    for name in rest.split(|c| c == '/' || (windows && c == '\\')) {
        let name = if windows {
            name.split(':').next().unwrap_or(name).trim_end_matches(' ')
        } else {
            name
        };
        match name {
            "" | "." => {}
            ".." => place.truncate((place.len() - 1).max(1)),
            _ if windows => place.push(name.trim_end_matches(['.', ' ']).to_owned()),
            _ => place.push(name.to_owned()),
        }
    }
    place
}

/// The names of a normalized path in the shape of [`resolve`], with nothing applied.
fn names_as_written(text: &str) -> Vec<String> {
    let windows = !text.starts_with('/');
    let (drive, rest) = text.split_at(if windows { 2 } else { 0 });
    let names = rest.split(if windows { '\\' } else { '/' });
    std::iter::once(drive)
        .chain(names.filter(|name| !name.is_empty()))
        .map(str::to_owned)
        .collect()
}

/// Flips the case of the ASCII letters `mask` selects.
fn flip_case(text: &str, mask: u64) -> String {
    text.chars()
        .enumerate()
        .map(|(at, c)| match c {
            _ if mask >> (at % 64) & 1 == 0 => c,
            'a'..='z' => c.to_ascii_uppercase(),
            _ => c.to_ascii_lowercase(),
        })
        .collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn no_text_makes_the_parser_panic(raw in any_path()) {
        let path = AbsPath::parse(&raw);
        let target = TargetPath::parse(&raw);
        // A literal target and a path are the same thing to both entry points.
        if let (Ok(path), Ok(target)) = (path, target) {
            prop_assert_eq!(target.scope(), &path);
            prop_assert_eq!(target.pattern(), None);
        }
    }

    #[test]
    fn accepted_path_never_leaves_its_root(
        root in prop_oneof![3 => plain_path(), 1 => any_path()],
        rest in prop_oneof![3 => mostly_plain_relative(), 1 => relative()],
    ) {
        let Ok(base) = AbsPath::parse(&root) else { return Ok(()) };
        let raw = root + &rest;
        let Ok(target) = TargetPath::parse(&raw) else { return Ok(()) };
        prop_assert!(target.scope().is_within(&base), "{} is outside {}", target, base);

        // The gate compares names as written, so nothing may be left for the file system to resolve.
        let reached = resolve(&raw);
        prop_assert_eq!(&names_as_written(&target.to_string()), &reached);
        prop_assert!(reached.starts_with(&resolve(&base.to_string())), "{:?} left {}", reached, base);
    }

    #[test]
    fn accepted_path_is_the_same_after_writing_and_reading(raw in any_path()) {
        if let Ok(path) = AbsPath::parse(&raw) {
            prop_assert_eq!(AbsPath::parse(&path.to_string()), Ok(path));
        }
        if let Ok(target) = TargetPath::parse(&raw) {
            prop_assert_eq!(TargetPath::parse(&target.to_string()), Ok(target));
        }
    }

    #[test]
    fn case_never_turns_a_refusal_into_an_acceptance(raw in any_path(), mask in any::<u64>()) {
        let other = flip_case(&raw, mask);
        prop_assert_eq!(AbsPath::parse(&raw).err(), AbsPath::parse(&other).err());
        prop_assert_eq!(TargetPath::parse(&raw).err(), TargetPath::parse(&other).err());
    }

    #[test]
    fn case_never_takes_a_path_out_of_a_denied_root(
        root in plain_path(),
        rest in vec(plain_name(), 0..3),
        mask in any::<u64>(),
    ) {
        let denied = AbsPath::parse(&root).unwrap();
        let raw = rest.iter().fold(root, |path, name| path + "/" + name);
        let path = AbsPath::parse(&flip_case(&raw, mask)).unwrap();
        prop_assert!(path.matches_denied_root(&denied), "{} escaped {}", path, denied);
    }

    #[test]
    fn device_prefix_is_always_refused(
        prefix in select(&["\\\\?\\", "\\\\.\\", "//?/", "//./", "\\/?\\"][..]),
        raw in prop_oneof![plain_path(), any_path()],
    ) {
        let raw = prefix.to_owned() + &raw;
        prop_assert!(AbsPath::parse(&raw).is_err(), "{raw:?}");
        prop_assert!(TargetPath::parse(&raw).is_err(), "{raw:?}");
    }

    /// On Windows each of these names the same file as the text without it.
    #[test]
    fn trailing_dots_spaces_and_streams_are_refused_on_windows(
        before in vec(plain_name(), 0..3),
        name in plain_name(),
        alias in prop_oneof!["[. ]{1,4}", ":[a-z]{0,6}", ":[a-z]{0,6}:[a-z]{1,6}"],
        after in vec(plain_name(), 0..3),
    ) {
        let mut names = before;
        names.push(name + &alias);
        names.extend(after);
        let raw = "C:\\".to_owned() + &names.join("\\");
        let expected = if alias.starts_with(':') {
            PathError::AlternateStream
        } else {
            PathError::TrailingDotOrSpace
        };
        prop_assert_eq!(AbsPath::parse(&raw), Err(expected));
        prop_assert_eq!(TargetPath::parse(&raw), Err(expected));
    }

    #[test]
    fn an_alias_never_turns_a_windows_refusal_into_an_acceptance(
        raw in path_from(WINDOWS_STARTS),
        alias in prop_oneof!["[. ]{1,4}", ":[a-z]{0,6}"],
    ) {
        let other = raw.clone() + &alias;
        if AbsPath::parse(&raw).is_err() {
            prop_assert!(AbsPath::parse(&other).is_err(), "{other:?}");
        }
        if TargetPath::parse(&raw).is_err() {
            prop_assert!(TargetPath::parse(&other).is_err(), "{other:?}");
        }
    }
}

/// The generators have to reach both answers, or the properties above would hold for nothing.
#[test]
fn oracle_and_generated_names_cover_both_answers() {
    let accepted = |raw: &str| AbsPath::parse(raw).is_ok();
    assert!(NAMES.iter().any(|name| accepted(&format!("C:\\{name}"))));
    assert!(NAMES.iter().any(|name| !accepted(&format!("C:\\{name}"))));
    assert_eq!(AbsPath::parse("/work").unwrap().style(), PathStyle::Posix);

    assert_eq!(resolve("c:/work/./a.txt. :s"), ["C:", "work", "a.txt"]);
    assert_eq!(resolve("C:\\work\\.. \\..\\..\\x"), ["C:", "x"]);
    assert_eq!(resolve("/work/../a\\b."), ["", "a\\b."]);
}
