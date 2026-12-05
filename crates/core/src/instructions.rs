//! Render the instruction layers into one managed block per tool, and a short one for requests.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;

pub(crate) const BEGIN_PREFIX: &str = "<!-- ads:begin instructions v";
pub(crate) const END_MARKER: &str = "<!-- ads:end -->";
const OTHER_PROVIDER_TAG: &str = "@other-provider ";
const LONG_ONLY_TAG: &str = "@long ";

/// Where a rule comes from. Declaration order is precedence order, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Conversation,
    Repository,
    Restricted,
    Personal,
    Common,
}

impl Layer {
    pub const STRONGEST_FIRST: [Layer; 5] = [
        Layer::Conversation,
        Layer::Repository,
        Layer::Restricted,
        Layer::Personal,
        Layer::Common,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Layer::Conversation => "conversation",
            Layer::Repository => "repository",
            Layer::Restricted => "restricted",
            Layer::Personal => "personal",
            Layer::Common => "common",
        }
    }
}

/// The value of the strongest layer among conflicting candidates, if there is any.
pub fn winner<T: Copy>(candidates: &[(Layer, T)]) -> Option<T> {
    candidates
        .iter()
        .min_by_key(|(layer, _)| *layer)
        .map(|(_, value)| *value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Claude,
    Agents,
    Gemini,
    Qwen,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Claude, Tool::Agents, Tool::Gemini, Tool::Qwen];

    pub const fn id(self) -> &'static str {
        match self {
            Tool::Claude => "claude",
            Tool::Agents => "agents",
            Tool::Gemini => "gemini",
            Tool::Qwen => "qwen",
        }
    }

    pub const fn file_name(self) -> &'static str {
        match self {
            Tool::Claude => "CLAUDE.md",
            Tool::Agents => "AGENTS.md",
            Tool::Gemini => "GEMINI.md",
            Tool::Qwen => "QWEN.md",
        }
    }
}

/// Rendering settings. The loader that fills them from the manifest lives elsewhere.
#[derive(Clone, Debug)]
pub struct Config {
    pub version: u32,
    pub max_bytes: usize,
    /// Folders where no work goes to another provider. Resolved, absolute paths.
    pub restricted_paths: Vec<String>,
    /// Values for the `{{name}}` markers.
    pub values: BTreeMap<String, String>,
    /// Appended to the lines that send work to another provider.
    pub other_provider_caveat: String,
}

impl Config {
    pub fn new(version: u32, max_bytes: usize) -> Self {
        Self {
            version,
            max_bytes,
            restricted_paths: Vec::new(),
            values: BTreeMap::new(),
            other_provider_caveat: "fora de pasta restrita".to_owned(),
        }
    }
}

/// The text layers rendered here; the repository and the conversation layers never are.
#[derive(Clone, Copy, Debug)]
pub struct Sources<'a> {
    pub common: &'a str,
    pub personal: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    MissingValue { layer: Layer, name: String },
    MalformedMarker { layer: Layer, line: usize },
    EmptyRestrictedPath,
    TooLarge { len: usize, max: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::MissingValue { layer, name } => {
                write!(
                    f,
                    "no value for marker {{{{{name}}}}} in the {} layer",
                    layer.id()
                )
            }
            Error::MalformedMarker { layer, line } => {
                write!(
                    f,
                    "malformed marker at line {line} of the {} layer",
                    layer.id()
                )
            }
            Error::EmptyRestrictedPath => f.write_str("a restricted path is empty"),
            Error::TooLarge { len, max } => write!(f, "rendered block has {len} bytes, over {max}"),
        }
    }
}

impl StdError for Error {}

/// Managed block for one tool: common, then personal, then the restricted folders.
pub fn render(tool: Tool, sources: &Sources, config: &Config) -> Result<String, Error> {
    block(&format!("para {}", tool.id()), false, sources, config)
}

/// Shorter block for executor requests: drops the lines tagged `@long`.
pub fn render_request(sources: &Sources, config: &Config) -> Result<String, Error> {
    block("para pedidos", true, sources, config)
}

fn block(target: &str, short: bool, sources: &Sources, config: &Config) -> Result<String, Error> {
    if config.restricted_paths.iter().any(|p| p.trim().is_empty()) {
        return Err(Error::EmptyRestrictedPath);
    }
    let order: Vec<&str> = Layer::STRONGEST_FIRST.iter().map(|l| l.id()).collect();
    let mut parts = vec![
        format!("{BEGIN_PREFIX}{} -->", config.version),
        format!("Gerado pelo ads {target}; edite a fonte, não este bloco."),
        format!("Precedência, da mais forte: {}.", order.join(" > ")),
        layer_text(Layer::Common, sources.common, short, config)?,
    ];
    if let Some(personal) = sources.personal {
        parts.push(layer_text(Layer::Personal, personal, short, config)?);
    }
    if !config.restricted_paths.is_empty() {
        let list: Vec<String> = config
            .restricted_paths
            .iter()
            .map(|p| format!("- {p}"))
            .collect();
        parts.push(format!(
            "## Pastas restritas\n\nNada destas pastas vai para outro provedor:\n\n{}",
            list.join("\n")
        ));
    }
    parts.push(END_MARKER.to_owned());
    let out = parts.join("\n\n") + "\n";
    if out.len() > config.max_bytes {
        return Err(Error::TooLarge {
            len: out.len(),
            max: config.max_bytes,
        });
    }
    Ok(out)
}

fn layer_text(layer: Layer, text: &str, short: bool, config: &Config) -> Result<String, Error> {
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let (mut line, mut other, mut long) = (raw, false, false);
        loop {
            if let Some(rest) = line.strip_prefix(OTHER_PROVIDER_TAG) {
                (line, other) = (rest, true);
            } else if let Some(rest) = line.strip_prefix(LONG_ONLY_TAG) {
                (line, long) = (rest, true);
            } else {
                break;
            }
        }
        if short && long {
            continue;
        }
        let mut expanded = expand(layer, index + 1, line, &config.values)?;
        if other {
            expanded = format!("{} ({})", expanded.trim_end(), config.other_provider_caveat);
        }
        lines.push(expanded);
    }
    Ok(lines.join("\n").trim().to_owned())
}

/// One pass: a substituted value is never scanned again, so values cannot inject markers.
fn expand(
    layer: Layer,
    line: usize,
    text: &str,
    values: &BTreeMap<String, String>,
) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find("}}")
            .ok_or(Error::MalformedMarker { layer, line })?;
        let name = after[..end].trim();
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            return Err(Error::MalformedMarker { layer, line });
        }
        let value = values.get(name).ok_or_else(|| Error::MissingValue {
            layer,
            name: name.to_owned(),
        })?;
        out.push_str(value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}
