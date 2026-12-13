//! The episode script: hosts, lines, pronunciations and the facts that listeners must hear.
//!
//! [`check_script`] reports every problem at once; [`parse_episode`] refuses a script with errors.

use crate::text::{fact_heard, proper_names, python_repr, word_count};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::LazyLock;

/// A script above this many hosts is a panel, not a podcast.
pub const MAX_HOSTS: usize = 4;
/// One turn above this many words is hard to follow by ear.
pub const MAX_LINE_WORDS: usize = 70;
/// One sentence above this many words is hard to follow by ear.
pub const MAX_SENTENCE_WORDS: usize = 25;
/// A conversational pace, used for the running time estimate.
pub const WORDS_PER_MINUTE: f64 = 170.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One problem in a script. An error stops rendering; a warning does not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub severity: Severity,
    #[serde(rename = "where")]
    pub at: String,
    pub message: String,
}

impl Issue {
    fn error(at: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            at: at.into(),
            message: message.into(),
        }
    }

    fn warning(at: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            at: at.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(f, "{severity} {}: {}", self.at, self.message)
    }
}

/// The script has errors. [`ScriptError::issues`] lists them all.
#[derive(Debug, Clone)]
pub struct ScriptError {
    pub issues: Vec<Issue>,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let errors: Vec<String> = self
            .issues
            .iter()
            .filter(|issue| issue.severity == Severity::Error)
            .map(|issue| format!("{}: {}", issue.at, issue.message))
            .collect();
        write!(f, "{}", errors.join("; "))
    }
}

impl std::error::Error for ScriptError {}

/// One voice of the show. `engine` None means the engine that owns `voice`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub voice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
}

/// One speaker turn. `pause` is extra silence in seconds before the turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub speaker: String,
    pub text: String,
    #[serde(default)]
    pub pause: f64,
}

/// A complete episode script.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Episode {
    pub title: String,
    pub hosts: Vec<Host>,
    pub lines: Vec<Line>,
    #[serde(default)]
    pub show: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "english")]
    pub language: String,
    #[serde(default)]
    pub pronunciations: BTreeMap<String, String>,
    #[serde(default)]
    pub critical_facts: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default = "first_seed")]
    pub seed: u32,
}

fn english() -> String {
    "en".to_owned()
}

const fn first_seed() -> u32 {
    1000
}

impl Episode {
    /// The host with this id.
    #[must_use]
    pub fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|host| host.id == id)
    }

    /// `text` with the pronunciations applied, as the engine must read it.
    #[must_use]
    pub fn spoken(&self, text: &str) -> String {
        let mut pairs: Vec<(&String, &String)> = self.pronunciations.iter().collect();
        pairs.sort_by_key(|(written, _)| std::cmp::Reverse(written.chars().count()));
        let mut out = text.to_owned();
        for (written, said) in pairs {
            out = replace_word(&out, written, said);
        }
        out
    }

    /// The written words of every line, in order.
    #[must_use]
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<&str>>()
            .join("\n")
    }

    /// The episode as the manifest stores it.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let hosts: Vec<Value> = self
            .hosts
            .iter()
            .map(|host| {
                let mut row = Map::new();
                row.insert("id".to_owned(), json!(host.id));
                if !host.name.is_empty() {
                    row.insert("name".to_owned(), json!(host.name));
                }
                row.insert("voice".to_owned(), json!(host.voice));
                if let Some(engine) = &host.engine {
                    row.insert("engine".to_owned(), json!(engine));
                }
                if !host.role.is_empty() {
                    row.insert("role".to_owned(), json!(host.role));
                }
                Value::Object(row)
            })
            .collect();
        let lines: Vec<Value> = self
            .lines
            .iter()
            .map(|line| {
                let mut row = Map::new();
                row.insert("speaker".to_owned(), json!(line.speaker));
                row.insert("text".to_owned(), json!(line.text));
                if line.pause != 0.0 {
                    row.insert("pause".to_owned(), json!(line.pause));
                }
                Value::Object(row)
            })
            .collect();
        json!({
            "title": self.title,
            "show": self.show,
            "description": self.description,
            "language": self.language,
            "seed": self.seed,
            "hosts": hosts,
            "lines": lines,
            "pronunciations": self.pronunciations,
            "critical_facts": self.critical_facts,
            "sources": self.sources,
        })
    }
}

/// Replace whole-word occurrences of `written` with `said`.
fn replace_word(text: &str, written: &str, said: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(written) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + written.len()..].chars().next();
        let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        out.push_str(&rest[..at]);
        if is_word(before) || is_word(after) {
            out.push_str(written);
        } else {
            out.push_str(said);
        }
        rest = &rest[at + written.len()..];
    }
    out.push_str(rest);
    out
}

/// `value` as text with its whitespace collapsed, or None when it is blank.
fn text_of(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|text| text.split_whitespace().collect::<Vec<&str>>().join(" "))
        .filter(|text| !text.is_empty())
}

fn strings_of(data: &Map<String, Value>, key: &str, issues: &mut Vec<Issue>) -> Vec<String> {
    let raw = data.get(key);
    let list = raw.and_then(Value::as_array);
    match list {
        Some(list) if list.iter().all(|value| text_of(Some(value)).is_some()) => list
            .iter()
            .filter_map(|value| text_of(Some(value)))
            .collect(),
        _ => {
            issues.push(Issue::error(key, "must be a list of nonblank strings"));
            Vec::new()
        }
    }
}

fn hosts_of(data: &Map<String, Value>, issues: &mut Vec<Issue>) -> Vec<Host> {
    let Some(raw_hosts) = data
        .get("hosts")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
    else {
        issues.push(Issue::error("hosts", "must be a nonempty list"));
        return Vec::new();
    };
    if raw_hosts.len() > MAX_HOSTS {
        issues.push(Issue::error(
            "hosts",
            format!("has {} entries; the limit is {MAX_HOSTS}", raw_hosts.len()),
        ));
    }
    let mut hosts = Vec::new();
    for (i, raw) in raw_hosts.iter().enumerate() {
        let at = format!("hosts[{i}]");
        let Some(row) = raw.as_object() else {
            issues.push(Issue::error(at, "must be an object"));
            continue;
        };
        let (Some(id), Some(voice)) = (text_of(row.get("id")), text_of(row.get("voice"))) else {
            issues.push(Issue::error(at, "needs a nonblank id and voice"));
            continue;
        };
        let name = text_of(row.get("name")).unwrap_or_else(|| id.clone());
        hosts.push(Host {
            id,
            name,
            voice,
            engine: text_of(row.get("engine")),
            role: text_of(row.get("role")).unwrap_or_default(),
        });
    }
    let ids: BTreeSet<&str> = hosts.iter().map(|host| host.id.as_str()).collect();
    if ids.len() != hosts.len() {
        issues.push(Issue::error("hosts", "host ids must be unique"));
    }
    let voices: BTreeSet<(Option<&str>, String)> = hosts
        .iter()
        .map(|host| (host.engine.as_deref(), host.voice.to_lowercase()))
        .collect();
    if voices.len() != hosts.len() {
        issues.push(Issue::warning(
            "hosts",
            "two hosts share one voice; listeners cannot tell them apart",
        ));
    }
    hosts
}

fn lines_of(data: &Map<String, Value>, ids: &BTreeSet<&str>, issues: &mut Vec<Issue>) -> Vec<Line> {
    let Some(raw_lines) = data
        .get("lines")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
    else {
        issues.push(Issue::error("lines", "must be a nonempty list"));
        return Vec::new();
    };
    let mut lines = Vec::new();
    for (i, raw) in raw_lines.iter().enumerate() {
        let at = format!("lines[{i}]");
        let Some(row) = raw.as_object() else {
            issues.push(Issue::error(at, "must be an object"));
            continue;
        };
        let speaker = text_of(row.get("speaker"));
        let Some(speaker) = speaker.filter(|speaker| ids.contains(speaker.as_str())) else {
            let known: Vec<&str> = ids.iter().copied().collect();
            issues.push(Issue::error(
                at,
                format!(
                    "speaker {:?} is not a host id ({})",
                    text_of(row.get("speaker")),
                    known.join(", ")
                ),
            ));
            continue;
        };
        let Some(text) = text_of(row.get("text")) else {
            issues.push(Issue::error(at, "text must be nonblank"));
            continue;
        };
        let mut pause = row.get("pause").and_then(Value::as_f64).unwrap_or(0.0);
        let is_number = row.get("pause").is_none_or(|value| value.is_number());
        if !is_number || !(0.0..=5.0).contains(&pause) {
            issues.push(Issue::error(
                at,
                "pause must be a number of seconds from 0 to 5",
            ));
            pause = 0.0;
        }
        lines.push(Line {
            speaker,
            text,
            pause,
        });
    }
    lines
}

/// The phrases that make a dialogue sound generated, and the rules that catch an echo.
struct Style {
    slop: Vec<Regex>,
    agreement: Regex,
    greeting: Regex,
    recap: Regex,
}

impl Style {
    fn new(slop: &[&str], agreement: &str, greeting: &str, recap: &str) -> Self {
        let compile = |pattern: &str| {
            Regex::new(&format!("(?i){pattern}"))
                .unwrap_or_else(|error| panic!("a craft rule does not compile: {error}"))
        };
        Self {
            slop: slop.iter().map(|pattern| compile(pattern)).collect(),
            agreement: compile(agreement),
            greeting: compile(greeting),
            recap: compile(recap),
        }
    }
}

const SLOP_EN: [&str; 17] = [
    r"\b(great|good|excellent) question\b",
    r"\b(that's|that is|it's) (so |really |absolutely )?(fascinating|mind-blowing|incredible)\b",
    r"\bmind-blowing\b",
    r"\b(let's|let us) (dive|jump) (in|into|right in)\b",
    r"\bdeep dive\b",
    r"\bdelv(e|es|ing)\b",
    r"\bbuckle up\b",
    r"\bgame[- ]changer\b",
    r"\btapestry\b",
    r"\ba testament to\b",
    r"\bat the end of the day\b",
    r"\bin today's (fast-paced )?world\b",
    r"\b(pivotal|intricate|interplay|meticulous(ly)?|fostering)\b",
    r"\bnot (just|only) [^.?!,]+, (but|it's)\b",
    r"\b(isn't|is not|wasn't|was not|it's not) (just |really )?[^.?!,]+[.,] (it's|it is|it was)\b",
    r"\bnext time on\b",
    r"\bstay tuned\b",
];
const SLOP_FR: [&str; 8] = [
    r"\b(bonne|excellente|super) question\b",
    r"\bc'est (vraiment |tellement |absolument )?(fascinant|incroyable|passionnant)\b",
    r"\bplong(eons|er) (dans|au c(oe|œ)ur)\b",
    r"\battachez vos ceintures\b",
    r"\bau final\b",
    r"\bpas (seulement|juste|simplement) [^.?!,]+, (mais|c'est)\b",
    r"\bce n'est pas [^.?!,]+, c'est\b",
    r"\b(restez à l'écoute|à la prochaine)\b",
];
/// A turn that starts with one of these only agrees. A few are natural; many sound like an echo.
const AGREEMENT_EN: &str = r"^(absolutely|exactly|totally|definitely|right|yeah|yes|oh,? wow|wow|true|precisely|indeed)( that| so)?\b[,.!?]";
const AGREEMENT_FR: &str = r"^(exactement|absolument|tout à fait|c'est vrai|c'est ça|oui|ouais|effectivement|en effet|carrément|voilà|ah oui|waouh|wow)\b[,.!?]";
const GREETING_EN: &str = r"^(welcome|hello|hi|hey)\b";
const GREETING_FR: &str = r"^(bienvenue|bonjour|salut|bonsoir)\b";
const RECAP_EN: &str = r"\b(to sum (it )?up|in summary|to recap|let's recap|the key takeaway|(here's|so) what (i'm|i am) taking (home|away)|my takeaway)\b";
const RECAP_FR: &str = r"\b(en résumé|pour résumer|en somme|pour récapituler|ce qu'il faut retenir|(voilà )?ce que je retiens)\b";

static EN: LazyLock<Style> =
    LazyLock::new(|| Style::new(&SLOP_EN, AGREEMENT_EN, GREETING_EN, RECAP_EN));
static FR: LazyLock<Style> =
    LazyLock::new(|| Style::new(&SLOP_FR, AGREEMENT_FR, GREETING_FR, RECAP_FR));
/// The upper-case abbreviations of a text, such as "FAQ".
static ACRONYM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z]{2,}s?\b").unwrap_or_else(|error| panic!("{error}")));
static DIGITS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d").unwrap_or_else(|error| panic!("{error}")));
static SENTENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^.?!]+[.?!]*").unwrap_or_else(|error| panic!("{error}")));

/// The craft rules of one language. A language without an entry gets only the checks that need no words.
fn style(language: &str) -> Option<&'static Style> {
    let language = language.to_lowercase();
    if language.starts_with("fr") {
        Some(&FR)
    } else if language.starts_with("en") {
        Some(&EN)
    } else {
        None
    }
}

/// Tell whether a text has a digit, which a voice may read as a number or as digits.
fn has_digit(text: &str) -> bool {
    DIGITS.is_match(text)
}

/// Add the warnings and errors that need the whole episode.
fn review(episode: &Episode, issues: &mut Vec<Issue>) {
    let known: BTreeSet<String> = episode
        .pronunciations
        .keys()
        .map(|written| written.to_uppercase())
        .collect();
    let mut spoken_counts: BTreeMap<&str, usize> = episode
        .hosts
        .iter()
        .map(|host| (host.id.as_str(), 0))
        .collect();
    for (i, line) in episode.lines.iter().enumerate() {
        let at = format!("lines[{i}]");
        let spoken = episode.spoken(&line.text);
        let words = word_count(&spoken);
        *spoken_counts.entry(line.speaker.as_str()).or_default() += words;
        if words > MAX_LINE_WORDS {
            issues.push(Issue::error(
                at.clone(),
                format!("has {words} words; split turns above {MAX_LINE_WORDS} words"),
            ));
        }
        if has_digit(&spoken) {
            issues.push(Issue::warning(
                at.clone(),
                "contains digits; write numbers as words or add a pronunciation",
            ));
        }
        for acronym in acronyms(&line.text) {
            if !known.contains(&acronym) {
                issues.push(Issue::warning(
                    at.clone(),
                    format!(
                        "{} has no pronunciation; the engine may spell it or guess",
                        python_repr(&acronym)
                    ),
                ));
            }
        }
        if i > 0 && episode.lines[i - 1].speaker == line.speaker && line.pause == 0.0 {
            issues.push(Issue::warning(
                at.clone(),
                "continues the same speaker; merge the turns or add a pause",
            ));
        }
    }
    let total: usize = spoken_counts.values().sum::<usize>().max(1);
    for (id, count) in &spoken_counts {
        if *count == 0 {
            issues.push(Issue::warning("hosts", format!("host {id:?} never speaks")));
        } else if episode.hosts.len() > 1 && *count as f64 / total as f64 > 0.75 {
            issues.push(Issue::warning(
                "hosts",
                format!(
                    "host {id:?} speaks {:.0}% of the words",
                    *count as f64 / total as f64 * 100.0
                ),
            ));
        }
    }
    let script = episode.text();
    for (i, fact) in episode.critical_facts.iter().enumerate() {
        if !fact_heard(fact, &script, 0.0, &episode.language) {
            issues.push(Issue::error(
                format!("critical_facts[{i}]"),
                format!("{fact:?} does not occur in the lines"),
            ));
        }
    }
    if episode.sources.is_empty() {
        issues.push(Issue::warning(
            "sources",
            "no sources; factual claims are not traceable",
        ));
    }
    review_craft(episode, issues);
}

/// The upper-case abbreviations of a text, such as "FAQ".
fn acronyms(text: &str) -> BTreeSet<String> {
    ACRONYM
        .find_iter(text)
        .map(|found| found.as_str().to_owned())
        .collect()
}

/// Add warnings for writing that sounds generated or is hard to follow by ear.
fn review_craft(episode: &Episode, issues: &mut Vec<Issue>) {
    let style = style(&episode.language);
    for (i, line) in episode.lines.iter().enumerate() {
        let at = format!("lines[{i}]");
        if sentence_too_long(&line.text) {
            issues.push(Issue::warning(
                at.clone(),
                format!("has a sentence above {MAX_SENTENCE_WORDS} words; split it"),
            ));
        }
        let text = line.text.replace('\u{2019}', "'");
        for pattern in style.map(|style| style.slop.as_slice()).unwrap_or_default() {
            if let Some(found) = pattern.find(&text) {
                issues.push(Issue::warning(
                    at.clone(),
                    format!(
                        "stock phrase {}; say something specific",
                        python_repr(found.as_str())
                    ),
                ));
            }
        }
    }
    let Some(style) = style else {
        return;
    };
    if episode.lines.is_empty() {
        return;
    }
    let texts: Vec<String> = episode
        .lines
        .iter()
        .map(|line| line.text.replace('\u{2019}', "'").trim().to_owned())
        .collect();
    if style.greeting.is_match(&texts[0]) {
        issues.push(Issue::warning(
            "lines[0]",
            "opens with a greeting; open with the hook, then name the show",
        ));
    }
    for (i, text) in texts
        .iter()
        .enumerate()
        .skip(episode.lines.len().saturating_sub(3))
    {
        if style.recap.is_match(text) {
            issues.push(Issue::warning(
                format!("lines[{i}]"),
                "ends with a recap; end on one takeaway or image",
            ));
        }
    }
    let agreeing = texts
        .iter()
        .filter(|text| style.agreement.is_match(text))
        .count();
    if agreeing > 2.max(episode.lines.len() / 8) {
        issues.push(Issue::warning(
            "lines",
            format!("{agreeing} turns start with bare agreement; react to the content"),
        ));
    }
    if episode.hosts.len() > 1 {
        for host in &episode.hosts {
            let turns: Vec<&Line> = episode
                .lines
                .iter()
                .filter(|line| line.speaker == host.id)
                .collect();
            let asks = turns
                .iter()
                .filter(|line| line.text.trim().ends_with('?'))
                .count();
            if turns.len() >= 4 && asks as f64 / turns.len() as f64 > 0.6 {
                issues.push(Issue::warning(
                    "hosts",
                    format!(
                        "host {} ends {asks} of {} turns with a question; give them reactions, guesses, \
                         opinions and pushback too",
                        python_repr(&host.id),
                        turns.len()
                    ),
                ));
            }
        }
    }
}

/// Tell whether a turn holds a sentence above the word limit.
fn sentence_too_long(text: &str) -> bool {
    SENTENCE
        .find_iter(text)
        .any(|sentence| word_count(sentence.as_str()) > MAX_SENTENCE_WORDS)
}

/// Validate a script. Return the episode, or None when errors stop parsing, and every issue.
#[must_use]
pub fn check_script(data: &Value) -> (Option<Episode>, Vec<Issue>) {
    let mut issues: Vec<Issue> = Vec::new();
    let Some(data) = data.as_object() else {
        return (None, vec![Issue::error("script", "must be a JSON object")]);
    };
    let title = text_of(data.get("title"));
    if title.is_none() {
        issues.push(Issue::error("title", "must be a nonblank string"));
    }
    let hosts = hosts_of(data, &mut issues);
    let ids: BTreeSet<&str> = hosts.iter().map(|host| host.id.as_str()).collect();
    let lines = lines_of(data, &ids, &mut issues);
    let mut pronunciations = BTreeMap::new();
    match data.get("pronunciations") {
        None => {}
        Some(Value::Object(rows)) => {
            let mut is_clean = true;
            for (written, said) in rows {
                match (
                    text_of(Some(&Value::String(written.clone()))),
                    text_of(Some(said)),
                ) {
                    (Some(written), Some(said)) => {
                        pronunciations.insert(written, said);
                    }
                    _ => is_clean = false,
                }
            }
            if !is_clean {
                issues.push(Issue::error(
                    "pronunciations",
                    "must map nonblank written forms to nonblank spoken forms",
                ));
                pronunciations.clear();
            }
        }
        Some(_) => {
            issues.push(Issue::error(
                "pronunciations",
                "must map nonblank written forms to nonblank spoken forms",
            ));
        }
    }
    let seed = match data.get("seed") {
        None => first_seed(),
        Some(value) => match value.as_u64() {
            Some(seed) if seed <= u64::from(i32::MAX as u32) => {
                u32::try_from(seed).unwrap_or(first_seed())
            }
            _ => {
                issues.push(Issue::error(
                    "seed",
                    "must be an integer from 0 to 2147483647",
                ));
                first_seed()
            }
        },
    };
    let language = text_of(data.get("language")).unwrap_or_else(english);
    let critical_facts = strings_of(data, "critical_facts", &mut issues);
    let sources = strings_of(data, "sources", &mut issues);
    if issues.iter().any(|issue| issue.severity == Severity::Error) {
        return (None, issues);
    }
    let episode = Episode {
        title: title.unwrap_or_default(),
        hosts,
        lines,
        show: text_of(data.get("show")).unwrap_or_default(),
        description: text_of(data.get("description")).unwrap_or_default(),
        language,
        pronunciations,
        critical_facts,
        sources,
        seed,
    };
    review(&episode, &mut issues);
    if issues.iter().any(|issue| issue.severity == Severity::Error) {
        return (None, issues);
    }
    (Some(episode), issues)
}

/// Validate a script and return the episode, or a [`ScriptError`] that lists every error.
pub fn parse_episode(data: &Value) -> Result<Episode, ScriptError> {
    let (episode, issues) = check_script(data);
    match episode {
        Some(episode) => Ok(episode),
        None => Err(ScriptError {
            issues: issues
                .into_iter()
                .filter(|issue| issue.severity == Severity::Error)
                .collect(),
        }),
    }
}

/// Accept a mapping, a JSON file path or JSON text, and return the validated episode.
pub fn load_episode(script: &Value) -> Result<Episode, ScriptError> {
    match script {
        Value::Object(_) => parse_episode(script),
        Value::String(text) => {
            let text = if text.trim_start().starts_with('{') {
                text.clone()
            } else {
                std::fs::read_to_string(expand(text)).map_err(|error| ScriptError {
                    issues: vec![Issue::error(
                        "script",
                        format!("cannot read {text:?}: {error}"),
                    )],
                })?
            };
            let data: Value = serde_json::from_str(&text).map_err(|error| ScriptError {
                issues: vec![Issue::error("script", format!("invalid JSON: {error}"))],
            })?;
            parse_episode(&data)
        }
        _ => Err(ScriptError {
            issues: vec![Issue::error(
                "script",
                "must be a JSON object, JSON text or a path",
            )],
        }),
    }
}

/// Resolve a leading tilde against the home folder.
#[must_use]
pub fn expand(path: &str) -> std::path::PathBuf {
    if let Some(rest) = path.strip_prefix("~")
        && let Some(home) = std::env::var_os("HOME")
    {
        return std::path::PathBuf::from(home).join(rest);
    }
    std::path::PathBuf::from(path)
}

/// Estimate the running time from the spoken words at a conversational pace.
#[must_use]
pub fn estimated_minutes(episode: &Episode) -> f64 {
    word_count(&episode.spoken(&episode.text())) as f64 / WORDS_PER_MINUTE
}

/// The names in a script, in their written and their spoken form; see [`proper_names`].
#[must_use]
pub fn script_names(episode: Option<&Episode>) -> BTreeSet<String> {
    let Some(episode) = episode else {
        return BTreeSet::new();
    };
    let mut names = proper_names(&episode.text());
    names.extend(proper_names(&episode.spoken(&episode.text())));
    names
}

/// Tell whether `text` holds `written` as a whole word.
#[must_use]
pub fn spoken_has(text: &str, written: &str) -> bool {
    text.match_indices(written).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + written.len()..].chars().next();
        let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !is_word(before) && !is_word(after)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script() -> Value {
        json!({
            "title": "The Salt Road",
            "show": "Long Roads",
            "language": "en",
            "hosts": [
                {"id": "ann", "name": "Ann", "voice": "M1"},
                {"id": "bo", "name": "Bo", "voice": "F1"}
            ],
            "lines": [
                {"speaker": "ann", "text": "Salt moved kingdoms before gold did."},
                {"speaker": "bo", "text": "And the caravans paid for it in silence."}
            ],
            "critical_facts": ["salt moved kingdoms"],
            "sources": ["Unesco trade routes"]
        })
    }

    #[test]
    fn a_valid_script_parses_without_errors() {
        let episode = parse_episode(&script()).expect("the script is valid");
        assert_eq!(episode.title, "The Salt Road");
        assert_eq!(episode.hosts.len(), 2);
        assert_eq!(episode.seed, 1000);
    }

    #[test]
    fn duplicate_host_ids_are_an_error() {
        let mut data = script();
        data["hosts"][1]["id"] = json!("ann");
        let (episode, issues) = check_script(&data);
        assert!(episode.is_none());
        assert!(issues.iter().any(|issue| issue.message.contains("unique")));
    }

    #[test]
    fn an_unknown_speaker_names_the_hosts() {
        let mut data = script();
        data["lines"][0]["speaker"] = json!("cy");
        let error = parse_episode(&data).expect_err("cy is not a host");
        assert!(error.to_string().contains("ann, bo"), "{error}");
    }

    #[test]
    fn digits_and_acronyms_warn() {
        let mut data = script();
        data["critical_facts"] = json!([]);
        data["lines"][0]["text"] = json!("The FAQ shipped 40 routes.");
        let episode = parse_episode(&data).expect("warnings do not stop a script");
        let (_, issues) = check_script(&data);
        assert!(issues.iter().any(|issue| issue.message.contains("digits")));
        assert!(issues.iter().any(|issue| issue.message.contains("FAQ")));
        assert_eq!(episode.lines[0].text, "The FAQ shipped 40 routes.");
    }

    #[test]
    fn a_long_turn_is_an_error() {
        let mut data = script();
        data["lines"][0]["text"] = json!(vec!["word"; 71].join(" "));
        let (_, issues) = check_script(&data);
        assert!(
            issues
                .iter()
                .any(|issue| issue.message.contains("split turns"))
        );
    }

    #[test]
    fn a_missing_fact_is_an_error() {
        let mut data = script();
        data["critical_facts"] = json!(["the salt tax doubled"]);
        let (episode, issues) = check_script(&data);
        assert!(episode.is_none());
        assert!(
            issues
                .iter()
                .any(|issue| issue.message.contains("does not occur"))
        );
    }

    #[test]
    fn pronunciations_apply_to_whole_words_only() {
        let mut data = script();
        data["pronunciations"] = json!({"FAQ": "fack"});
        data["critical_facts"] = json!([]);
        data["lines"][0]["text"] = json!("A FAQ, not a FAQtory.");
        let episode = parse_episode(&data).expect("the script is valid");
        assert_eq!(
            episode.spoken(&episode.lines[0].text),
            "A fack, not a FAQtory."
        );
    }

    #[test]
    fn stock_phrases_warn() {
        let mut data = script();
        data["lines"][0]["text"] = json!("That is a great question, and a real deep dive.");
        let (_, issues) = check_script(&data);
        assert!(
            issues
                .iter()
                .filter(|issue| issue.message.contains("stock phrase"))
                .count()
                >= 2
        );
    }

    #[test]
    fn a_greeting_opens_no_episode() {
        let mut data = script();
        data["lines"][0]["text"] = json!("Welcome back to the show.");
        let (_, issues) = check_script(&data);
        assert!(
            issues
                .iter()
                .any(|issue| issue.message.contains("opens with a greeting"))
        );
    }

    #[test]
    fn the_running_time_follows_the_spoken_words() {
        let episode = parse_episode(&script()).expect("the script is valid");
        assert!((estimated_minutes(&episode) - 14.0 / WORDS_PER_MINUTE).abs() < 1e-9);
    }

    /// The script of the Python craft tests: two hosts, one pronunciation and one critical fact.
    fn craft_script(language: &str) -> Value {
        json!({
            "title": "Walls",
            "language": language,
            "hosts": [
                {"id": "a", "name": "Ann", "voice": "M1"},
                {"id": "b", "name": "Ben", "voice": "F2"}
            ],
            "pronunciations": {"Qin": "Chin"},
            "critical_facts": ["Ming dynasty"],
            "sources": ["Unesco list 438"],
            "lines": [
                {"speaker": "a", "text": "Who built the wall?"},
                {"speaker": "b", "text": "Qin Shi Huang joined it, and the Ming dynasty rebuilt it."}
            ]
        })
    }

    /// The (place, first part of the message) pairs of every warning, as the Python tests read them.
    fn warnings_of(data: &Value) -> BTreeSet<(String, String)> {
        check_script(data)
            .1
            .into_iter()
            .filter(|issue| issue.severity == Severity::Warning)
            .map(|issue| {
                (
                    issue.at.clone(),
                    issue
                        .message
                        .split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_owned(),
                )
            })
            .collect()
    }

    fn pairs(items: &[(&str, &str)]) -> BTreeSet<(String, String)> {
        items
            .iter()
            .map(|(at, message)| ((*at).to_owned(), (*message).to_owned()))
            .collect()
    }

    #[test]
    fn craft_rules_flag_generated_sounding_dialogue() {
        let mut data = craft_script("en");
        data["lines"] = json!([
            {"speaker": "a", "text": "Welcome to the show. Let's dive in. Who built the wall?"},
            {"speaker": "b", "text": "Great question! It is not just a wall, but a network."},
            {"speaker": "a", "text": "Absolutely. So who started it?"},
            {"speaker": "b", "text": "Exactly. The Qin did, and the Ming dynasty rebuilt it."},
            {"speaker": "a", "text": "Right. Why brick?"},
            {"speaker": "b", "text": "Totally. Brick lasts."},
            {"speaker": "a", "text": "Did it work?"},
            {"speaker": "b", "text": "Yes. Sometimes."},
            {"speaker": "a", "text": "To sum up, many walls. Is that fair?"}
        ]);
        let warnings = warnings_of(&data);
        for expected in pairs(&[
            ("lines[0]", "opens with a greeting"),
            ("lines[0]", "stock phrase \"Let's dive in\""),
            ("lines[1]", "stock phrase 'Great question'"),
            ("lines[1]", "stock phrase 'not just a wall, but'"),
            ("lines[8]", "ends with a recap"),
        ]) {
            assert!(
                warnings.contains(&expected),
                "missing {expected:?} in {warnings:?}"
            );
        }
        assert!(
            warnings
                .iter()
                .any(|(at, message)| at == "lines" && message.contains("bare agreement")),
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|(at, message)| at == "hosts" && message.contains("'a' ends 5 of 5 turns")),
            "{warnings:?}"
        );
    }

    #[test]
    fn craft_rules_catch_a_contrast_across_two_sentences_and_an_announced_takeaway() {
        let mut data = craft_script("en");
        data["lines"][0]["text"] = json!("The map wasn't the clue. It was the pump.");
        data["lines"][1]["text"] = json!("Here's what I'm taking home: water carries it.");
        let warnings = warnings_of(&data);
        assert!(
            warnings.contains(&(
                "lines[0]".to_owned(),
                "stock phrase \"wasn't the clue. It was\"".to_owned()
            )),
            "{warnings:?}"
        );
        assert!(
            warnings.contains(&("lines[1]".to_owned(), "ends with a recap".to_owned())),
            "{warnings:?}"
        );
    }

    #[test]
    fn french_craft_rules_use_french_phrases() {
        let mut data = craft_script("fr");
        data["lines"][0]["text"] =
            json!("Bonjour à tous. Bonne question, qui a construit le mur ?");
        data["lines"][1]["text"] =
            json!("Voilà ce que je retiens : ce n’est pas un mur, c’est un réseau.");
        let warnings = warnings_of(&data);
        for expected in pairs(&[
            ("lines[0]", "opens with a greeting"),
            ("lines[0]", "stock phrase 'Bonne question'"),
            ("lines[1]", "stock phrase \"ce n'est pas un mur, c'est\""),
            ("lines[1]", "ends with a recap"),
        ]) {
            assert!(
                warnings.contains(&expected),
                "missing {expected:?} in {warnings:?}"
            );
        }
    }

    #[test]
    fn craft_rules_leave_unknown_languages_to_length_checks() {
        let mut data = craft_script("pl");
        data["lines"][0]["text"] = json!("Great question. Who built the wall?");
        assert_eq!(check_script(&data).1, Vec::new());
        let long = format!("{}.", vec!["word"; 26].join(" "));
        data["lines"][1]["text"] = json!(long);
        assert!(
            check_script(&data)
                .1
                .iter()
                .any(|issue| issue.message.contains("sentence above")),
            "{:?}",
            check_script(&data).1
        );
    }
}
