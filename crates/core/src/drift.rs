//! Drift check for the installed instruction blocks: compares each target with the rendered text and sweeps for stale phrases.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::digest::sha256_text;
use crate::instructions::{BEGIN_PREFIX, END_MARKER};

/// Settings; the defaults live in `defaults/instructions-drift.toml`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Phrases that must not appear in the swept texts. Case-insensitive, never empty.
    pub stale_phrases: Vec<String>,
    /// Hours between two runs of the scheduled check, from 1 to 720.
    pub interval_hours: u32,
}

pub const DEFAULT_CONFIG: &str = include_str!("../../../defaults/instructions-drift.toml");

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Parse(String),
    EmptyPhrase,
    Interval(u32),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Parse(cause) => write!(f, "invalid drift settings: {cause}"),
            ConfigError::EmptyPhrase => f.write_str("a stale phrase is empty"),
            ConfigError::Interval(h) => write!(f, "interval_hours {h} is outside 1..=720"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_toml(input: &str) -> Result<Self, ConfigError> {
        let config: Config =
            toml::from_str(input).map_err(|e| ConfigError::Parse(e.message().to_owned()))?;
        if config.stale_phrases.iter().any(|p| p.trim().is_empty()) {
            return Err(ConfigError::EmptyPhrase);
        }
        if !(1..=720).contains(&config.interval_hours) {
            return Err(ConfigError::Interval(config.interval_hours));
        }
        Ok(config)
    }

    /// Whether the scheduled check should run now. A clock that went back counts as due.
    pub fn is_due(&self, last_run_secs: Option<u64>, now_secs: u64) -> bool {
        match last_run_secs {
            None => true,
            Some(last) => {
                now_secs < last || now_secs - last >= u64::from(self.interval_hours) * 3600
            }
        }
    }
}

/// An install target: `content` is `None` when the file does not exist.
#[derive(Clone, Copy, Debug)]
pub struct Target<'a> {
    pub id: &'a str,
    pub content: Option<&'a str>,
}

/// A text swept for stale phrases (handoffs, request rules, memory indexes).
#[derive(Clone, Copy, Debug)]
pub struct Sweep<'a> {
    pub id: &'a str,
    pub content: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockState {
    Current,
    /// File or managed block absent.
    Missing,
    /// Block differs from the rendered one, or the file has invalid managed markers.
    Edited,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetReport {
    pub id: String,
    pub state: BlockState,
    pub installed_hash: Option<String>,
    pub expected_hash: String,
}

/// Where a stale phrase was found. The line text is left out on purpose: it may hold anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaleHit {
    pub source: String,
    pub phrase: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub targets: Vec<TargetReport>,
    pub stale: Vec<StaleHit>,
}

/// One-line counts for the panel. The screen text is built from these by the UI (i18n).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub missing: usize,
    pub edited: usize,
    pub stale: usize,
}

impl Summary {
    pub fn is_clean(&self) -> bool {
        self.missing + self.edited + self.stale == 0
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_clean() {
            return f.write_str("instructions: no drift");
        }
        write!(
            f,
            "instructions drift: {} missing, {} edited, {} stale",
            self.missing, self.edited, self.stale
        )
    }
}

impl Report {
    pub fn summary(&self) -> Summary {
        let count = |s| self.targets.iter().filter(|t| t.state == s).count();
        Summary {
            missing: count(BlockState::Missing),
            edited: count(BlockState::Edited),
            stale: self.stale.len(),
        }
    }
}

/// Compares every target with `rendered` and sweeps the texts. Reports only; it never proposes a decision.
pub fn check(
    rendered: &str,
    targets: &[Target<'_>],
    sweeps: &[Sweep<'_>],
    config: &Config,
) -> Report {
    let expected = match block_of(rendered) {
        Found::Whole(block) => block_hash(block),
        _ => block_hash(rendered),
    };
    let targets = targets
        .iter()
        .map(|t| {
            let (state, installed_hash) = match t.content.map(block_of) {
                None | Some(Found::None) => (BlockState::Missing, None),
                Some(Found::Invalid(block)) => (BlockState::Edited, Some(block_hash(block))),
                Some(Found::Whole(block)) => {
                    let hash = block_hash(block);
                    let state = if hash == expected {
                        BlockState::Current
                    } else {
                        BlockState::Edited
                    };
                    (state, Some(hash))
                }
            };
            TargetReport {
                id: t.id.to_owned(),
                state,
                installed_hash,
                expected_hash: expected.clone(),
            }
        })
        .collect();
    Report {
        targets,
        stale: sweep(sweeps, &config.stale_phrases),
    }
}

/// Apply Unicode case folding for case-insensitive matching.
/// Handles common cases not covered by simple to_lowercase():
/// - ß (U+00DF) -> ss
/// - Greek sigma: ς (U+03C2), σ (U+03C3), Σ (U+03A3) -> σ
fn casefold(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'ß' => result.push_str("ss"),
            'Σ' | 'σ' | 'ς' => result.push('σ'),
            _ => result.push_str(&ch.to_lowercase().to_string()),
        }
    }
    result
}

fn sweep(sweeps: &[Sweep<'_>], phrases: &[String]) -> Vec<StaleHit> {
    let folded: Vec<(String, &String)> = phrases
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| (casefold(p), p))
        .collect();
    let mut hits = Vec::new();
    for s in sweeps {
        for (index, line) in s.content.lines().enumerate() {
            let folded_line = casefold(line);
            for (needle, phrase) in &folded {
                if folded_line.contains(needle) {
                    hits.push(StaleHit {
                        source: s.id.to_owned(),
                        phrase: (*phrase).clone(),
                        line: index + 1,
                    });
                }
            }
        }
    }
    hits
}

enum Found<'a> {
    None,
    /// Invalid markers: the text from the first marker line to the end of the file.
    Invalid(&'a str),
    Whole(&'a str),
}

fn is_begin_marker(line: &str) -> bool {
    line.strip_prefix(BEGIN_PREFIX)
        .and_then(|rest| rest.strip_suffix(" -->"))
        .is_some_and(|digits| {
            digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u32>().is_ok()
        })
}

fn is_marker_line(line: &str) -> bool {
    let trimmed = line.trim();
    is_begin_marker(trimmed) || trimmed == END_MARKER
}

fn block_of(text: &str) -> Found<'_> {
    let (mut start, mut end, mut offset) = (None, None, 0);
    for line in text.split_inclusive('\n') {
        let at = offset;
        offset += line.len();
        if !is_marker_line(line) {
            continue;
        }
        let marker = line.trim_end();
        if start.is_none() && is_begin_marker(marker) {
            start = Some(at);
        } else if start.is_some() && end.is_none() && marker == END_MARKER {
            end = Some(at + marker.len());
        } else {
            return Found::Invalid(&text[start.unwrap_or(at)..]);
        }
    }
    match (start, end) {
        (Some(start), Some(end)) => Found::Whole(&text[start..end]),
        (Some(start), None) => Found::Invalid(&text[start..]),
        (None, _) => Found::None,
    }
}

/// Line endings and trailing blanks do not count as edits; everything else does.
fn block_hash(block: &str) -> String {
    let normalized: Vec<&str> = block.lines().map(str::trim_end).collect();
    sha256_text(normalized.join("\n").trim().as_bytes())
}
