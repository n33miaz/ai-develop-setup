//! Name of the next session in a handoff chain, built from a configurable pattern.

use std::error::Error;
use std::fmt;

use serde::Deserialize;

use crate::timestamp::instant_key;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/session-naming.toml");

const MAX_PATTERN_CHARS: usize = 128;
const MAX_PROJECT_CHARS: usize = 256;
/// Largest session number the handoff record contract accepts.
const MAX_NUMBER: u64 = 9_007_199_254_740_991;
const DATE_BYTES: usize = 10;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    pattern: String,
    max_project_chars: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Project,
    Number,
    Date,
}

#[derive(Debug)]
enum Part {
    Text(String),
    Field(Field),
}

#[derive(Debug)]
pub struct SessionNaming {
    parts: Vec<Part>,
    max_project_chars: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    Parse(String),
    MaxProjectChars(usize),
    PatternTooLong,
    PatternControlCharacter,
    /// A brace that does not form `{project}`, `{number}` or `{date}`.
    Placeholder,
    /// One of the three fields is missing or repeats.
    FieldCount,
    /// What follows `{number}` would make the number unreadable.
    AmbiguousNumber,
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "invalid session naming: {message}"),
            Self::MaxProjectChars(value) => {
                write!(f, "max_project_chars {value} is out of range")
            }
            Self::PatternTooLong => f.write_str("session name pattern is too long"),
            Self::PatternControlCharacter => {
                f.write_str("session name pattern has a control character")
            }
            Self::Placeholder => f.write_str("session name pattern has an unknown placeholder"),
            Self::FieldCount => {
                f.write_str("session name pattern needs project, number and date once each")
            }
            Self::AmbiguousNumber => f.write_str(
                "session name pattern must not follow the number with a digit or a field",
            ),
        }
    }
}

impl Error for PolicyError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    EmptyProject,
    ProjectTooLong,
    ProjectControlCharacter,
    /// The date is not a calendar date written as `YYYY-MM-DD`.
    Date,
    /// The previous name does not follow the pattern for this project.
    PreviousName,
    NumberOverflow,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EmptyProject => "project name is empty",
            Self::ProjectTooLong => "project name is too long",
            Self::ProjectControlCharacter => "project name has a control character",
            Self::Date => "date is not a valid YYYY-MM-DD date",
            Self::PreviousName => "previous session name does not match the pattern",
            Self::NumberOverflow => "session number is out of range",
        })
    }
}

impl Error for NameError {}

impl SessionNaming {
    pub fn from_toml(input: &str) -> Result<Self, PolicyError> {
        let raw: RawPolicy = toml::from_str(input)
            .map_err(|error| PolicyError::Parse(error.message().to_owned()))?;
        if !(1..=MAX_PROJECT_CHARS).contains(&raw.max_project_chars) {
            return Err(PolicyError::MaxProjectChars(raw.max_project_chars));
        }
        Ok(Self {
            parts: parse_pattern(&raw.pattern)?,
            max_project_chars: raw.max_project_chars,
        })
    }

    /// Without a previous name the session is number 1; otherwise the previous number plus one.
    /// The previous name must carry the same project and follow the current pattern.
    pub fn next_name(
        &self,
        project: &str,
        previous: Option<&str>,
        date: &str,
    ) -> Result<String, NameError> {
        self.check_project(project)?;
        if !is_date(date) {
            return Err(NameError::Date);
        }
        let number = match previous {
            None => 1,
            Some(name) => {
                let current = self.read_number(project, name)?;
                if current >= MAX_NUMBER {
                    return Err(NameError::NumberOverflow);
                }
                current + 1
            }
        };
        Ok(self.render(project, number, date))
    }

    /// Name of the session with a number the caller already knows, such as one from the handoff
    /// chain. No previous name is read, so the pattern may change in the middle of a chain.
    pub fn name(&self, project: &str, number: u64, date: &str) -> Result<String, NameError> {
        self.check_project(project)?;
        if !is_date(date) {
            return Err(NameError::Date);
        }
        if !(1..=MAX_NUMBER).contains(&number) {
            return Err(NameError::NumberOverflow);
        }
        Ok(self.render(project, number, date))
    }

    fn render(&self, project: &str, number: u64, date: &str) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.clone(),
                Part::Field(Field::Project) => project.to_owned(),
                Part::Field(Field::Number) => number.to_string(),
                Part::Field(Field::Date) => date.to_owned(),
            })
            .collect()
    }

    fn check_project(&self, project: &str) -> Result<(), NameError> {
        if project.chars().any(char::is_control) {
            return Err(NameError::ProjectControlCharacter);
        }
        if project.trim().is_empty() {
            return Err(NameError::EmptyProject);
        }
        if project.chars().count() > self.max_project_chars {
            return Err(NameError::ProjectTooLong);
        }
        Ok(())
    }

    fn read_number(&self, project: &str, name: &str) -> Result<u64, NameError> {
        let mut rest = name;
        let mut digits = "";
        for part in &self.parts {
            let after = match part {
                Part::Text(text) => rest.strip_prefix(text.as_str()),
                Part::Field(Field::Project) => rest.strip_prefix(project),
                Part::Field(Field::Date) => rest
                    .split_at_checked(DATE_BYTES)
                    .and_then(|(date, after)| is_date(date).then_some(after)),
                Part::Field(Field::Number) => {
                    let end = rest
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(rest.len());
                    let (number, after) = rest.split_at(end);
                    digits = number;
                    Some(after)
                }
            };
            rest = after.ok_or(NameError::PreviousName)?;
        }
        if !rest.is_empty() || digits.is_empty() || digits.starts_with('0') {
            return Err(NameError::PreviousName);
        }
        // Only digits reach this point, so the sole parse failure is a number too large.
        digits.parse().map_err(|_| NameError::NumberOverflow)
    }
}

fn is_date(date: &str) -> bool {
    date.len() == DATE_BYTES && instant_key(&format!("{date}T00:00:00Z")).is_some()
}

fn parse_pattern(pattern: &str) -> Result<Vec<Part>, PolicyError> {
    if pattern.chars().count() > MAX_PATTERN_CHARS {
        return Err(PolicyError::PatternTooLong);
    }
    if pattern.chars().any(char::is_control) {
        return Err(PolicyError::PatternControlCharacter);
    }
    let mut parts = Vec::new();
    let mut rest = pattern;
    while !rest.is_empty() {
        let brace = rest.find(['{', '}']).unwrap_or(rest.len());
        if brace > 0 {
            parts.push(Part::Text(rest[..brace].to_owned()));
            rest = &rest[brace..];
            continue;
        }
        let (field, after) = [
            ("{project}", Field::Project),
            ("{number}", Field::Number),
            ("{date}", Field::Date),
        ]
        .into_iter()
        .find_map(|(token, field)| Some((field, rest.strip_prefix(token)?)))
        .ok_or(PolicyError::Placeholder)?;
        parts.push(Part::Field(field));
        rest = after;
    }
    for wanted in [Field::Project, Field::Number, Field::Date] {
        let found = parts
            .iter()
            .filter(|part| matches!(part, Part::Field(field) if *field == wanted))
            .count();
        if found != 1 {
            return Err(PolicyError::FieldCount);
        }
    }
    let ambiguous = parts.windows(2).any(|pair| {
        matches!(pair[0], Part::Field(Field::Number))
            && match &pair[1] {
                Part::Text(text) => text.starts_with(|c: char| c.is_ascii_digit()),
                Part::Field(_) => true,
            }
    });
    if ambiguous {
        return Err(PolicyError::AmbiguousNumber);
    }
    Ok(parts)
}
