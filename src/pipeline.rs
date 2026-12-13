//! The production pipeline: check, render with ASR verification and retakes, master and evaluate.

use crate::audio::{AudioError, Clip};
use crate::script::{
    Episode, Issue, ScriptError, ScriptError as Script, Severity, check_script, estimated_minutes,
    expand, load_episode, script_names,
};
use crate::speech::{Audio, Engines, SpeechApi, SpeechError, SpeechSpan, Transcription};
use crate::text::{
    WordErrors, fact_heard_with, proper_names, word_count, word_errors, word_errors_with,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The judge transcribes a part of the mix of at most this many seconds.
pub const JUDGE_PART_SECONDS: f64 = 60.0;
/// A judge part holds whole lines and ends after a line whose text hash ranks high among its neighbours.
pub const JUDGE_MIN_PART_SECONDS: f64 = 20.0;
/// Silence before and after each judge part.
pub const JUDGE_PAD: f64 = 0.2;
/// Each changed line in `changes.mp3` starts this many seconds early and ends this many seconds late.
const REVIEW_LEAD: f64 = 1.0;
const REVIEW_TAIL: f64 = 0.3;
const REVIEW_GAP: f64 = 1.0;
/// Vis refuses to transcribe audio shorter than one second.
const MIN_HEARD_SECONDS: f64 = 1.05;
const TURN_GAP: f64 = 0.4;
/// An answer follows a question faster than a new turn follows a statement.
const QUESTION_GAP: f64 = 0.25;
/// Each turn gap varies by up to this many seconds, so the hosts do not alternate like a metronome.
const GAP_JITTER: f64 = 0.08;
const SAME_SPEAKER_GAP: f64 = 0.25;
const LEAD_IN: f64 = 0.3;
const TAIL: f64 = 0.8;
const MIN_WORDS_PER_SECOND: f64 = 1.2;
/// A voice that speaks short lines at almost 6 words/s skips words, which the WER check catches.
const MAX_WORDS_PER_SECOND: f64 = 5.5;
/// The settings that a render fingerprint covers; change the pipeline, and old renders are not reused.
const PIPELINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A pipeline step failed.
#[derive(Debug)]
pub enum PipelineError {
    Script(ScriptError),
    Audio(AudioError),
    Speech(SpeechError),
    Io(std::io::Error),
    Argument(String),
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Script(error) => write!(f, "{error}"),
            Self::Audio(error) => write!(f, "{error}"),
            Self::Speech(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Argument(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PipelineError {}

impl From<ScriptError> for PipelineError {
    fn from(error: ScriptError) -> Self {
        Self::Script(error)
    }
}

impl From<AudioError> for PipelineError {
    fn from(error: AudioError) -> Self {
        Self::Audio(error)
    }
}

impl From<SpeechError> for PipelineError {
    fn from(error: SpeechError) -> Self {
        Self::Speech(error)
    }
}

impl From<std::io::Error> for PipelineError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Pass thresholds for an episode. The defaults suit a spoken-word podcast.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gates {
    pub max_wer: f64,
    pub min_fact_recall: f64,
    pub target_lufs: f64,
    pub lufs_tolerance: f64,
    pub max_true_peak: f64,
    pub min_wpm: f64,
    pub max_wpm: f64,
    pub max_pause: f64,
    pub max_clipped: usize,
}

impl Default for Gates {
    fn default() -> Self {
        Self {
            max_wer: 0.05,
            min_fact_recall: 1.0,
            target_lufs: -16.0,
            lufs_tolerance: 1.0,
            max_true_peak: -1.0,
            min_wpm: 120.0,
            max_wpm: 190.0,
            max_pause: 2.0,
            max_clipped: 0,
        }
    }
}

/// A voice that a host can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceChoice {
    pub id: String,
    pub label: String,
    pub engine: String,
    pub language: Option<String>,
    pub is_imported: bool,
}

/// The result of `check`: issues, size and the voice that each host gets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScriptCheck {
    pub is_ready: bool,
    pub issues: Vec<Issue>,
    pub words: usize,
    pub minutes: f64,
    pub voices: BTreeMap<String, String>,
}

impl ScriptCheck {
    /// The issues that stop a render.
    #[must_use]
    pub fn errors(&self) -> Vec<&Issue> {
        self.issues
            .iter()
            .filter(|issue| issue.severity == Severity::Error)
            .collect()
    }
}

impl fmt::Display for ScriptCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let head = format!(
            "{}: {} words, about {} min",
            if self.is_ready { "Ready" } else { "Not ready" },
            self.words,
            trim_number(self.minutes)
        );
        let mut rows = vec![head];
        if !self.voices.is_empty() {
            let voices: Vec<String> = self
                .voices
                .iter()
                .map(|(host, voice)| format!("{host} = {voice}"))
                .collect();
            rows.push(format!("Voices: {}", voices.join(", ")));
        }
        for issue in &self.issues {
            rows.push(format!("- {issue}"));
        }
        write!(f, "{}", rows.join("\n"))
    }
}

fn trim_number(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    text.to_owned()
}

/// The take that the episode uses for one line, with its verification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub line: usize,
    pub speaker: String,
    pub text: String,
    pub engine: String,
    pub voice: String,
    pub seed: u32,
    pub attempts: usize,
    pub wer: f64,
    pub heard: String,
    pub start: f64,
    pub end: f64,
    pub is_verified: bool,
    pub is_cached: bool,
    #[serde(default)]
    pub pace: f64,
    /// The engine that wrote `heard`: the ASR engine, or the judge when it heard the take better.
    #[serde(default)]
    pub heard_by: String,
    /// The cache key: the take is `takes/<key>.wav`, and a new key means new audio.
    #[serde(default)]
    pub key: String,
}

impl Take {
    /// Why the verifier did not accept the take, or an empty string.
    #[must_use]
    pub fn problem(&self) -> String {
        if self.is_verified {
            return String::new();
        }
        format!("WER {:.0}%, {:.1} words/s", self.wer * 100.0, self.pace)
    }
}

/// One part of the mix that the judge engine heard. A part holds whole lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgePart {
    #[serde(skip)]
    speech_spans: Vec<SpeechSpan>,
    pub first_line: usize,
    pub last_line: usize,
    pub start: f64,
    pub end: f64,
    pub heard: String,
    #[serde(default)]
    pub reference_words: usize,
    #[serde(default)]
    pub errors: usize,
    #[serde(default)]
    pub wer: f64,
    #[serde(default)]
    pub is_cached: bool,
}

/// One critical fact: the engines that heard it and where the script says it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactCheck {
    pub fact: String,
    pub heard_by: Vec<String>,
    pub line: Option<usize>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    #[serde(default)]
    pub judge_heard: String,
    #[serde(default)]
    pub take_heard: String,
}

impl FactCheck {
    /// Whether any engine heard the fact.
    #[must_use]
    pub fn is_heard(&self) -> bool {
        !self.heard_by.is_empty()
    }
}

impl fmt::Display for FactCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut at = match self.line {
            Some(line) => format!("lines[{line}]"),
            None => "no line says it".to_owned(),
        };
        if let (Some(start), Some(end)) = (self.start, self.end) {
            at.push_str(&format!(", {}-{}", clock(start), clock(end)));
        }
        if self.is_heard() {
            return write!(
                f,
                "\"{}\" ({at}): heard by {}",
                self.fact,
                self.heard_by.join(", ")
            );
        }
        let judge = if self.judge_heard.is_empty() {
            String::new()
        } else {
            format!("; the judge heard \"{}\"", self.judge_heard)
        };
        let take = if self.take_heard.is_empty() {
            String::new()
        } else {
            format!("; the take check heard \"{}\"", self.take_heard)
        };
        write!(f, "\"{}\" ({at}){judge}{take}", self.fact)
    }
}

/// Measured quality of finished audio against its script, and the gates that failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quality {
    /// Voice activity from Vis on the episode clock, not the silent gaps of the mix.
    #[serde(default)]
    pub speech_spans: Vec<SpeechSpan>,
    pub wer: f64,
    pub reference_words: usize,
    pub facts_heard: usize,
    pub facts_total: usize,
    pub missing_facts: Vec<String>,
    pub lufs: f64,
    pub true_peak: f64,
    pub lra: f64,
    pub seconds: f64,
    pub words_per_minute: f64,
    pub longest_pause: f64,
    pub long_pauses: usize,
    pub clipped_samples: usize,
    pub failures: Vec<String>,
    #[serde(default)]
    pub transcript: String,
    #[serde(default)]
    pub facts: Vec<FactCheck>,
    #[serde(default)]
    pub parts: Vec<JudgePart>,
}

impl Quality {
    /// Whether every gate passed.
    #[must_use]
    pub fn is_passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// The share of the critical facts that an engine heard.
    #[must_use]
    pub fn fact_recall(&self) -> f64 {
        if self.facts_total == 0 {
            1.0
        } else {
            self.facts_heard as f64 / self.facts_total as f64
        }
    }
}

impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = if self.is_passed() {
            "PASSED".to_owned()
        } else {
            format!("FAILED: {}", self.failures.join("; "))
        };
        let mut rows = vec![
            verdict,
            format!(
                "WER {:.1}% of {} words · facts {}/{} · {:.1} LUFS · peak {:.1} dBTP · LRA {:.1}",
                self.wer * 100.0,
                self.reference_words,
                self.facts_heard,
                self.facts_total,
                self.lufs,
                self.true_peak,
                self.lra
            ),
            format!(
                "{:.1} min · {:.0} words/min · longest pause {:.1} s · clipped {}",
                self.seconds / 60.0,
                self.words_per_minute,
                self.longest_pause,
                self.clipped_samples
            ),
        ];
        if !self.missing_facts.is_empty() {
            rows.push(format!("Missing facts: {}", self.missing_facts.join(", ")));
        }
        for fact in self.facts.iter().filter(|fact| !fact.is_heard()) {
            rows.push(format!("- {fact}"));
        }
        for fact in self.facts.iter().filter(|fact| {
            fact.is_heard()
                && !fact
                    .heard_by
                    .iter()
                    .any(|source| source.starts_with("mix:"))
        }) {
            rows.push(format!("Heard only by a second engine: {fact}"));
        }
        let mut ragged: Vec<&JudgePart> =
            self.parts.iter().filter(|part| part.errors > 0).collect();
        ragged.sort_by(|a, b| {
            b.wer
                .partial_cmp(&a.wer)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for part in ragged.into_iter().take(3) {
            let heard: String = part.heard.chars().take(160).collect();
            rows.push(format!(
                "Judge part lines[{}-{}] ({}-{}): WER {:.0}%, heard \"{heard}\"",
                part.first_line,
                part.last_line,
                clock(part.start),
                clock(part.end),
                part.wer * 100.0
            ));
        }
        write!(f, "{}", rows.join("\n"))
    }
}

/// A rendered episode: files, takes and the measured quality.
#[derive(Debug, Clone, PartialEq)]
pub struct Render {
    pub audio: PathBuf,
    pub transcript: PathBuf,
    pub manifest: PathBuf,
    pub takes: Vec<Take>,
    pub retakes: usize,
    pub unverified: Vec<usize>,
    pub render_seconds: f64,
    pub quality: Quality,
    /// The lines whose audio differs from the earlier render in the same directory.
    pub changed: Vec<usize>,
    /// `changes.mp3`: only the changed lines, each with one second before it.
    pub review: Option<PathBuf>,
    /// True when the script, voices, settings and code did not change, so nothing was rendered again.
    pub is_skipped: bool,
}

impl fmt::Display for Render {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cached = self.takes.iter().filter(|take| take.is_cached).count();
        let head = if self.is_skipped {
            "Unchanged since the last render: nothing was rendered again.\n"
        } else {
            ""
        };
        let label = if self.is_skipped {
            "Changed in the last render"
        } else {
            "Changed lines"
        };
        let listen = self
            .review
            .as_ref()
            .map(|review| format!("; listen: {}", review.display()))
            .unwrap_or_default();
        let changes = if self.changed.is_empty() {
            String::new()
        } else {
            let lines: Vec<String> = self.changed.iter().map(usize::to_string).collect();
            format!("{label}: {}{listen}\n", lines.join(", "))
        };
        let unverified: Vec<String> = self
            .takes
            .iter()
            .filter(|take| !take.is_verified)
            .map(|take| format!("lines[{}] ({})", take.line, take.problem()))
            .collect();
        let unverified = if unverified.is_empty() {
            "none".to_owned()
        } else {
            unverified.join(", ")
        };
        write!(
            f,
            "{}\n{head}{changes}{} lines ({cached} cached), {} retakes, unverified: {unverified}, rendered in {:.1} min\n{}",
            self.audio.display(),
            self.takes.len(),
            self.retakes,
            self.render_seconds / 60.0,
            self.quality
        )
    }
}

/// The SHA-256 in hex of some bytes, cut to the 20 digits that the cache keys use.
fn sha_of(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest
        .iter()
        .take(10)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A string as Python's `json.dumps` writes it: double quotes, and only ASCII escapes.
#[must_use]
pub fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii() && u32::from(c) >= 0x20 => out.push(c),
            c if u32::from(c) < 0x10000 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => {
                let rest = u32::from(c) - 0x1_0000;
                let high = 0xD800 + (rest >> 10);
                let low = 0xDC00 + (rest & 0x3FF);
                out.push_str(&format!("\\u{high:04x}\\u{low:04x}"));
            }
        }
    }
    out.push('"');
    out
}

/// The cache key of some parts: Python's `sha256(json.dumps(parts))[:20]`, so old caches still match.
#[must_use]
pub fn sha(parts: &[Value]) -> String {
    sha_of(python_json(&Value::Array(parts.to_vec())).as_bytes())
}

/// Text as Python's `json.dumps` writes it: sorted keys, `", "` and `": "` separators, ASCII only.
#[must_use]
pub fn python_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => json_string(text),
        Value::Array(rows) => {
            let rows: Vec<String> = rows.iter().map(python_json).collect();
            format!("[{}]", rows.join(", "))
        }
        Value::Object(rows) => {
            let mut keys: Vec<&String> = rows.keys().collect();
            keys.sort();
            let pairs: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}: {}", json_string(key), python_json(&rows[key])))
                .collect();
            format!("{{{}}}", pairs.join(", "))
        }
    }
}

/// The speech seed of one take of line `index`.
///
/// The seed comes from the speaker, the text and the count of earlier lines with the same speaker and
/// text, not from the position. An inserted or removed line therefore keeps the other takes.
fn seed_of(episode: &Episode, index: usize, attempt: usize) -> u32 {
    let line = &episode.lines[index];
    let same = episode.lines[..index]
        .iter()
        .filter(|other| other.speaker == line.speaker && other.text == line.text)
        .count();
    let hash = hash_value(&sha(&[json!(line.speaker), json!(line.text), json!(same)]));
    u32::try_from(
        (u128::from(episode.seed) + hash + 104_729 * attempt as u128) % u128::from(i32::MAX as u32),
    )
    .unwrap_or(0)
}

/// The seed that version 0.1 gave a take by line position, so its cached takes stay in use.
fn legacy_seed(episode: &Episode, index: usize, attempt: usize) -> u32 {
    u32::try_from(
        (u128::from(episode.seed) + 7919 * index as u128 + 104_729 * attempt as u128)
            % u128::from(i32::MAX as u32),
    )
    .unwrap_or(0)
}

/// The number that a hexadecimal hash spells, as Python's `int(digest, 16)` reads it.
fn hash_value(digest: &str) -> u128 {
    u128::from_str_radix(digest, 16).unwrap_or(0)
}

/// The silence before line `index`, without its own `pause`.
fn gap_of(episode: &Episode, index: usize) -> f64 {
    if index == 0 {
        return LEAD_IN;
    }
    let before = &episode.lines[index - 1];
    let line = &episode.lines[index];
    if before.speaker == line.speaker {
        return SAME_SPEAKER_GAP;
    }
    let base = if before.text.trim_end().ends_with('?') {
        QUESTION_GAP
    } else {
        TURN_GAP
    };
    // The two lines give the jitter, so a render keeps its timeline and an edit moves only its own gaps.
    let same = (1..index)
        .filter(|j| {
            let j = *j;
            let (a, b) = (&episode.lines[j - 1], &episode.lines[j]);
            a.speaker == before.speaker
                && a.text == before.text
                && b.speaker == line.speaker
                && b.text == line.text
        })
        .count();
    let hash = hash_value(&sha(&[
        json!(episode.seed),
        json!(before.speaker),
        json!(before.text),
        json!(line.speaker),
        json!(line.text),
        json!(same),
    ]));
    let jitter = ((hash % 1001) as f64 / 500.0 - 1.0) * GAP_JITTER;
    round_to(base + jitter, 3)
}

fn round_to(value: f64, places: u32) -> f64 {
    let factor = 10f64.powi(i32::try_from(places).unwrap_or(3));
    (value * factor).round() / factor
}

fn clock(seconds: f64) -> String {
    format!("{}:{:04.1}", (seconds / 60.0) as i64, seconds % 60.0)
}

fn vtt_time(seconds: f64) -> String {
    let hours = (seconds / 3600.0) as i64;
    let minutes = ((seconds % 3600.0) / 60.0) as i64;
    let rest = seconds % 60.0;
    format!("{hours:02}:{minutes:02}:{rest:06.3}")
}

/// The manifest of an earlier render, or an empty object when the file is missing or broken.
fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn write_json(path: &Path, value: &Value) -> Result<(), PipelineError> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| PipelineError::Argument(error.to_string()))?;
    crate::audio::write_atomic(path, text.as_bytes())?;
    Ok(())
}

/// Resolve a relative path against the session workspace.
#[must_use]
pub fn workspace_value(value: &str, workspace_root: &Path) -> PathBuf {
    let path = expand(value);
    if path.is_absolute() {
        path
    } else {
        workspace_root.join(path)
    }
}

/// The voices that hosts can use, by engine. `language` None keeps every language.
///
/// An engine that fails is left out. An error when every engine failed.
pub async fn voices<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    engine: Option<&str>,
    language: Option<&str>,
) -> Result<Vec<VoiceChoice>, PipelineError> {
    let mut out = Vec::new();
    let mut failures = Vec::new();
    let names: Vec<String> = match engine {
        Some(name) => vec![name.to_owned()],
        None => vec![engines.tts.clone(), engines.cloning.clone()],
    };
    for name in &names {
        match api.voices(Some(name.clone())).await {
            Ok(found) => out.extend(found.into_iter().map(|voice| VoiceChoice {
                id: voice.id,
                label: voice.label,
                engine: name.clone(),
                language: voice.language,
                is_imported: voice.is_imported,
            })),
            // An engine that is not installed has no voices.
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    if failures.len() == names.len() && !names.is_empty() {
        return Err(PipelineError::Argument(format!(
            "no speech engine answered: {}",
            failures.join("; ")
        )));
    }
    if let Some(language) = language {
        let want = language.to_lowercase();
        out.retain(|voice| match &voice.language {
            Some(found) => found.to_lowercase().starts_with(&want),
            None => true,
        });
    }
    Ok(out)
}

/// Map each host to (engine, voice id), and report the hosts without a voice.
pub async fn resolve<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    episode: &Episode,
) -> Result<(BTreeMap<String, (String, String)>, Vec<Issue>), PipelineError> {
    let catalog = voices(api, engines, None, None).await?;
    let mut chosen = BTreeMap::new();
    let mut issues = Vec::new();
    for (i, host) in episode.hosts.iter().enumerate() {
        let mut want = host.voice.to_lowercase();
        let mut engine = host.engine.clone();
        // Accept the `engine:voice` form that the error below lists.
        let split = want
            .split_once(':')
            .map(|(prefix, rest)| (prefix.to_owned(), rest.to_owned()));
        if let Some((prefix, rest)) = split
            && !rest.is_empty()
            && engine.as_deref().is_none_or(|engine| engine == prefix)
            && catalog.iter().any(|voice| voice.engine == prefix)
        {
            want = rest;
            engine = Some(prefix);
        }
        let found = catalog.iter().find(|voice| {
            engine
                .as_deref()
                .is_none_or(|engine| engine == voice.engine)
                && (voice.id.to_lowercase() == want || voice.label.to_lowercase() == want)
        });
        match found {
            Some(voice) => {
                chosen.insert(host.id.clone(), (voice.engine.clone(), voice.id.clone()));
            }
            None => {
                let names: BTreeSet<String> = catalog
                    .iter()
                    .filter(|voice| {
                        host.engine
                            .as_deref()
                            .is_none_or(|engine| engine == voice.engine)
                    })
                    .map(|voice| format!("{}:{}", voice.engine, voice.id))
                    .collect();
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                issues.push(Issue {
                    severity: Severity::Error,
                    at: format!("hosts[{i}]"),
                    message: format!(
                        "voice {:?} is not available; use one of {}",
                        host.voice,
                        names.join(", ")
                    ),
                });
            }
        }
    }
    Ok((chosen, issues))
}

/// Validate a script and its voices without speaking.
pub async fn check<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    script: &Value,
) -> Result<ScriptCheck, PipelineError> {
    let (episode, issues) = match load_episode(script) {
        Ok(episode) => {
            let (_, issues) = check_script(&episode.to_json());
            (Some(episode), issues)
        }
        Err(error) => (None, error.issues),
    };
    let Some(episode) = episode else {
        return Ok(ScriptCheck {
            is_ready: false,
            issues,
            words: 0,
            minutes: 0.0,
            voices: BTreeMap::new(),
        });
    };
    let (chosen, mut all) = resolve(api, engines, &episode).await?;
    all.extend(issues);
    Ok(ScriptCheck {
        is_ready: !all.iter().any(|issue| issue.severity == Severity::Error),
        issues: all,
        words: word_count(&episode.spoken(&episode.text())),
        minutes: round_to(estimated_minutes(&episode), 2),
        voices: chosen
            .iter()
            .map(|(host, (engine, voice))| (host.clone(), format!("{engine}:{voice}")))
            .collect(),
    })
}

/// The saved facts about one cached take.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    seed: u32,
    heard: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    judged: Option<String>,
}

/// One take, before the timeline places it.
#[derive(Debug, Clone)]
struct Draft {
    seed: u32,
    attempts: usize,
    wer: f64,
    heard: String,
    heard_by: String,
    pace: f64,
    is_verified: bool,
    is_cached: bool,
    key: String,
}

/// The judge cache key of one part: its engine name and its audio, as Python keyed it.
fn sha_engine_wav(engine: &str, wav: &[u8]) -> String {
    let mut bytes = engine.as_bytes().to_vec();
    bytes.extend_from_slice(wav);
    sha_of(&bytes)
}

/// The cache key of a take. A take that version 0.1 cached under its position seed gets the new key.
fn take_key(
    cache: &Path,
    engine: &str,
    voice: &str,
    spoken: &str,
    seed: u32,
    legacy: u32,
    asr: &str,
) -> String {
    let key = sha(&[
        json!(engine),
        json!(voice),
        json!(spoken),
        json!(seed),
        json!(asr),
    ]);
    let old = sha(&[
        json!(engine),
        json!(voice),
        json!(spoken),
        json!(legacy),
        json!(asr),
    ]);
    let old_wav = cache.join(format!("{old}.wav"));
    if !cache.join(format!("{key}.wav")).exists()
        && old_wav.exists()
        && cache.join(format!("{old}.json")).exists()
    {
        // The WAV comes first: a JSON file means that its WAV is complete.
        for suffix in [".wav", ".json"] {
            let from = cache.join(format!("{old}{suffix}"));
            let to = cache.join(format!("{key}{suffix}"));
            if let Ok(bytes) = std::fs::read(&from) {
                let _ = crate::audio::write_atomic(&to, &bytes);
            }
        }
    }
    key
}

/// Speak the first take of line `index` early, so it runs while the line before is verified.
async fn speak_ahead<S: SpeechApi>(
    api: &S,
    episode: &Episode,
    chosen: &BTreeMap<String, (String, String)>,
    engines: &Engines,
    cache: &Path,
    index: usize,
) -> Result<Option<Audio>, PipelineError> {
    let Some(line) = episode.lines.get(index) else {
        return Ok(None);
    };
    let Some((engine, voice)) = chosen.get(&line.speaker) else {
        return Ok(None);
    };
    let spoken = episode.spoken(&line.text);
    let seed = seed_of(episode, index, 0);
    let key = take_key(
        cache,
        engine,
        voice,
        &spoken,
        seed,
        legacy_seed(episode, index, 0),
        &engines.asr,
    );
    if cache.join(format!("{key}.wav")).exists() && cache.join(format!("{key}.json")).exists() {
        // The take comes from the cache, so there is nothing to speak.
        return Ok(None);
    }
    Ok(Some(
        api.speak(
            spoken,
            engine.clone(),
            voice.clone(),
            seed,
            Some(episode.language.clone()),
        )
        .await?,
    ))
}

/// What the ASR engine hears in one take. A take under a second gets silence after it, as Vis needs.
async fn hear<S: SpeechApi>(api: &S, engine: &str, clip: &Clip) -> Result<String, PipelineError> {
    let padded = crate::audio::pad(clip, MIN_HEARD_SECONDS);
    let wav = crate::audio::encode_wav(&padded);
    Ok(api
        .transcribe(
            wav,
            Some(engine.to_owned()),
            Duration::from_secs(crate::speech::TRANSCRIBE_TIMEOUT),
        )
        .await?
        .text
        .trim()
        .to_owned())
}

/// What an engine hears in a clip, part by part: its cost grows faster than the length.
async fn judge<S: SpeechApi>(
    api: &S,
    engine: &str,
    clip: &Clip,
    timeout: Duration,
) -> Result<Transcription, PipelineError> {
    let mut heard = Transcription::default();
    let mut samples = 0_u64;
    for part in crate::audio::split(clip, JUDGE_PART_SECONDS, 10.0) {
        let wav = crate::audio::encode_wav(&part);
        let result = api
            .transcribe(wav, Some(engine.to_owned()), timeout)
            .await?;
        let offset = samples * 1000 / u64::from(clip.rate);
        samples += part.samples.len() as u64;
        let text = result.text.trim();
        if !heard.text.is_empty() && !text.is_empty() {
            heard.text.push(' ');
        }
        heard.text.push_str(text);
        for span in result.speech_spans {
            heard.speech_spans.push(SpeechSpan {
                start_ms: offset + span.start_ms,
                end_ms: offset + span.end_ms,
            });
        }
    }
    Ok(heard)
}

/// The judge hears a padded part. Cache local times, since edits can move the part.
fn episode_spans(spans: Vec<SpeechSpan>, start: f64, end: f64) -> Vec<SpeechSpan> {
    let first = (start * 1000.).round() as u64;
    let last = (end * 1000.).round() as u64;
    let pad = (JUDGE_PAD * 1000.).round() as u64;
    let at = |ms: u64| (first + ms.saturating_sub(pad)).min(last);
    spans
        .into_iter()
        .filter_map(|s| {
            let (start_ms, end_ms) = (at(s.start_ms), at(s.end_ms));
            (start_ms < end_ms).then_some(SpeechSpan { start_ms, end_ms })
        })
        .collect()
}

fn wer_of(names: &BTreeSet<String>, language: &str, references: &[&str], heard: &str) -> f64 {
    references
        .iter()
        .map(|reference| word_errors_with(reference, heard, language, names, None).wer())
        .fold(f64::MAX, f64::min)
}

/// Speak one line until ASR confirms it, and return the best clip with its record.
#[expect(
    clippy::too_many_arguments,
    reason = "One line needs its place, its voice, the cache, the retake policy and the early take."
)]
async fn take<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    episode: &Episode,
    index: usize,
    engine: &str,
    voice: &str,
    cache: &Path,
    max_takes: usize,
    max_wer: f64,
    first: Option<Audio>,
) -> Result<(Clip, Draft), PipelineError> {
    let line = &episode.lines[index];
    let spoken = episode.spoken(&line.text);
    let words = word_count(&spoken);
    let names: BTreeSet<String> = proper_names(&line.text)
        .union(&proper_names(&spoken))
        .cloned()
        .collect();
    let mut best: Option<(bool, f64, Clip, Draft)> = None;
    let mut is_cached_any = true;
    let mut attempts = 0;
    let mut first = first;
    for attempt in 0..max_takes.max(1) {
        attempts = attempt + 1;
        let seed = seed_of(episode, index, attempt);
        let key = take_key(
            cache,
            engine,
            voice,
            &spoken,
            seed,
            legacy_seed(episode, index, attempt),
            &engines.asr,
        );
        let wav_path = cache.join(format!("{key}.wav"));
        let meta_path = cache.join(format!("{key}.json"));
        let (clip, saved) = if wav_path.exists() && meta_path.exists() {
            let clip = crate::audio::decode_file(&wav_path, crate::audio::RATE)?;
            let saved: Saved = serde_json::from_str(&std::fs::read_to_string(&meta_path)?)
                .map_err(|error| PipelineError::Argument(format!("{error}")))?;
            (clip, saved)
        } else {
            is_cached_any = false;
            // The first take may already be spoken: the render speaks one line ahead.
            let audio: Audio = match first.take() {
                Some(ahead) => ahead,
                None => {
                    api.speak(
                        spoken.clone(),
                        engine.to_owned(),
                        voice.to_owned(),
                        seed,
                        Some(episode.language.clone()),
                    )
                    .await?
                }
            };
            let clip = crate::audio::trim(
                &crate::audio::decode(&audio.bytes, crate::audio::RATE)?,
                -45.0,
                0.06,
            );
            let heard = hear(api, &engines.asr, &clip).await?;
            let saved = Saved {
                seed,
                heard,
                judged: None,
            };
            // The WAV comes first: a JSON file means that its WAV is complete.
            crate::audio::write_wav(&wav_path, &clip)?;
            let text = serde_json::to_string(&saved)
                .map_err(|error| PipelineError::Argument(error.to_string()))?;
            crate::audio::write_atomic(&meta_path, text.as_bytes())?;
            (clip, saved)
        };
        let mut heard = saved.heard.clone();
        let mut heard_by = engines.asr.clone();
        let mut saved = saved;
        let mut wer = wer_of(&names, &episode.language, &[&spoken, &line.text], &heard);
        if wer > max_wer && engines.judge != engines.asr {
            // A recognizer can hear one language as another. A take fails only when the judge mishears it too.
            if saved.judged.is_none() {
                saved.judged = Some(hear(api, &engines.judge, &clip).await?);
                let text = serde_json::to_string(&saved)
                    .map_err(|error| PipelineError::Argument(error.to_string()))?;
                crate::audio::write_atomic(&meta_path, text.as_bytes())?;
            }
            let judged = saved.judged.clone().unwrap_or_default();
            let judged_wer = wer_of(&names, &episode.language, &[&spoken, &line.text], &judged);
            if judged_wer < wer {
                wer = judged_wer;
                heard = judged;
                heard_by = engines.judge.clone();
            }
        }
        let pace = if clip.seconds() > 0.0 {
            words as f64 / clip.seconds()
        } else {
            0.0
        };
        let ok = wer <= max_wer && (MIN_WORDS_PER_SECOND..=MAX_WORDS_PER_SECOND).contains(&pace);
        let draft = Draft {
            seed: saved.seed,
            attempts,
            wer: round_to(wer, 4),
            heard,
            heard_by,
            pace: round_to(pace, 2),
            is_verified: ok,
            is_cached: is_cached_any,
            key,
        };
        let better = match &best {
            None => true,
            Some((was_ok, was_wer, _, _)) => {
                (ok, !was_ok) == (true, false) && (ok || wer < *was_wer)
            }
        };
        if better {
            best = Some((ok, wer, clip.clone(), draft));
        }
        if ok {
            break;
        }
    }
    let Some((_, _, clip, draft)) = best else {
        return Err(PipelineError::Argument(format!(
            "line {index} needs max_takes above zero"
        )));
    };
    let draft = Draft {
        attempts,
        is_cached: is_cached_any && draft.is_cached,
        ..draft
    };
    Ok((clip, draft))
}

/// Group lines into judge parts: (first, last) line pairs that fit the judge limit with their pads.
#[must_use]
pub fn judge_spans(takes: &[Take]) -> Vec<(usize, usize)> {
    if takes.is_empty() {
        return Vec::new();
    }
    let window = JUDGE_MIN_PART_SECONDS;
    let rank: Vec<u128> = takes
        .iter()
        .map(|take| hash_value(&sha(&[json!(take.speaker), json!(take.text)])))
        .collect();
    let begin = takes[0].start;
    let finish = takes[takes.len() - 1].end;
    let mut cuts = Vec::new();
    for (i, take) in takes.iter().enumerate().take(takes.len() - 1) {
        if take.end - begin < window || finish - take.end < window {
            continue;
        }
        let mut j = i as isize - 1;
        while j >= 0 && take.end - takes[j as usize].end <= window && rank[j as usize] < rank[i] {
            j -= 1;
        }
        let mut k = i + 1;
        while k < takes.len() && takes[k].end - take.end <= window && rank[k] < rank[i] {
            k += 1;
        }
        // An equal line nearby, such as a second "Yes.", stops the cut on both lines.
        let before_is_far = j < 0 || take.end - takes[j as usize].end > window;
        let after_is_far = k == takes.len() || takes[k].end - take.end > window;
        if before_is_far && after_is_far {
            cuts.push(i);
        }
    }
    let mut spans = Vec::new();
    let mut first = 0;
    for last in cuts.into_iter().chain(std::iter::once(takes.len() - 1)) {
        spans.extend(fit_part(takes, first, last));
        first = last + 1;
    }
    spans
}

/// Cut lines `first` to `last` into parts of about the same length that fit the judge limit with their pads.
fn fit_part(takes: &[Take], first: usize, last: usize) -> Vec<(usize, usize)> {
    let limit = JUDGE_PART_SECONDS - 2.0 * JUDGE_PAD;
    let length = takes[last].end - takes[first].start;
    if length <= limit || first == last {
        return vec![(first, last)];
    }
    let target = length / (length / limit).ceil().max(1.0);
    let mut spans = Vec::new();
    let mut start = first;
    for i in first..last {
        if takes[i + 1].end - takes[start].start > limit
            || takes[i].end - takes[start].start >= target
        {
            spans.push((start, i));
            start = i + 1;
        }
    }
    spans.push((start, last));
    spans
}

/// The lines whose audio is not in the earlier render of the same directory.
fn changed_lines(earlier: &Value, takes: &[Take]) -> Vec<usize> {
    let Some(rows) = earlier.get("takes").and_then(Value::as_array) else {
        return Vec::new();
    };
    if rows.is_empty() {
        return Vec::new();
    }
    // The cache key covers the spoken text too, so a new pronunciation is a change.
    let identity = |row: &Value| -> String {
        match row.get("key").and_then(Value::as_str) {
            Some(key) if !key.is_empty() => key.to_owned(),
            _ => {
                let field = |name: &str| {
                    row.get(name)
                        .map(|value| value.to_string().trim_matches('"').to_owned())
                        .unwrap_or_default()
                };
                format!(
                    "{}|{}|{}|{}|{}",
                    field("speaker"),
                    field("text"),
                    field("engine"),
                    field("voice"),
                    field("seed")
                )
            }
        }
    };
    let mut before: BTreeMap<String, usize> = BTreeMap::new();
    for row in rows {
        *before.entry(identity(row)).or_default() += 1;
    }
    let mut out = Vec::new();
    for take in takes {
        let row = serde_json::to_value(take).unwrap_or(Value::Null);
        let key = identity(&row);
        match before.get_mut(&key) {
            Some(count) if *count > 0 => *count -= 1,
            _ => out.push(take.line),
        }
    }
    out
}

/// Rebuild the result of an earlier, unchanged render from its manifest.
fn restore(
    data: &Value,
    final_file: &Path,
    vtt: &Path,
    manifest: &Path,
) -> Result<Render, PipelineError> {
    let takes: Vec<Take> = serde_json::from_value(
        data.get("takes")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
    )
    .map_err(|error| PipelineError::Argument(error.to_string()))?;
    let takes: Vec<Take> = takes
        .into_iter()
        .map(|take| Take {
            is_cached: true,
            ..take
        })
        .collect();
    let quality: Quality =
        serde_json::from_value(data.get("quality").cloned().unwrap_or(json!({})))
            .map_err(|error| PipelineError::Argument(error.to_string()))?;
    let unverified: Vec<usize> = takes
        .iter()
        .filter(|take| !take.is_verified)
        .map(|take| take.line)
        .collect();
    let review = data
        .get("review")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|path| path.exists());
    let changed: Vec<usize> = data
        .get("changed")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_u64().map(|line| line as usize))
                .collect()
        })
        .unwrap_or_default();
    Ok(Render {
        audio: final_file.to_path_buf(),
        transcript: vtt.to_path_buf(),
        manifest: manifest.to_path_buf(),
        takes,
        retakes: 0,
        unverified,
        render_seconds: 0.0,
        quality,
        changed,
        review,
        is_skipped: true,
    })
}

/// The errors of the better of two forms: the written text, where a heard spoken form counts as written,
/// or the spoken text.
fn errors_of(episode: &Episode, heard: &str, text: &str) -> WordErrors {
    let language = &episode.language;
    let written = word_errors_with(
        text,
        heard,
        language,
        &BTreeSet::new(),
        Some(&episode.pronunciations),
    );
    let spoken = word_errors(episode.spoken(text).as_str(), heard, language);
    if spoken.wer() < written.wer() {
        spoken
    } else {
        written
    }
}

/// How a render runs: retake limits, gates, and the callback that hears each line.
pub struct RenderOptions<'a> {
    pub max_takes: usize,
    pub max_wer: f64,
    pub gates: Gates,
    pub force: bool,
    /// Called as each line finishes, with its place and what happened.
    pub progress: Option<Progress<'a>>,
}

/// A listener of the render: each line's place, the total, and what happened.
pub type Progress<'a> = &'a dyn Fn(usize, usize, &str);

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        Self {
            max_takes: 3,
            max_wer: 0.08,
            gates: Gates::default(),
            force: false,
            progress: None,
        }
    }
}

/// Speak every line, verify it with ASR, retake failed lines, then master and evaluate.
pub async fn render<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    script: &Value,
    out_dir: &Path,
    options: RenderOptions<'_>,
) -> Result<Render, PipelineError> {
    let started = Instant::now();
    let episode = load_episode(script)?;
    let (chosen, voice_issues) = resolve(api, engines, &episode).await?;
    if !voice_issues.is_empty() {
        return Err(PipelineError::Script(Script {
            issues: voice_issues,
        }));
    }
    let gates = options.gates;
    let cache = out_dir.join("takes");
    std::fs::create_dir_all(&cache)?;
    let script_text = episode.text();
    let manifest = out_dir.join("manifest.json");
    let final_file = out_dir.join("episode.mp3");
    let vtt = out_dir.join("episode.vtt");
    let voices: BTreeMap<String, String> = chosen
        .iter()
        .map(|(host, (engine, voice))| (host.clone(), format!("{engine}:{voice}")))
        .collect();
    let fingerprint = sha(&[
        episode.to_json(),
        json!(voices),
        json!(engines.asr),
        json!(engines.judge),
        json!(options.max_takes),
        json!(options.max_wer),
        serde_json::to_value(gates).unwrap_or(Value::Null),
        json!(PIPELINE_VERSION),
    ]);
    let earlier = read_json(&manifest);
    let every_take_cached = earlier
        .get("takes")
        .and_then(Value::as_array)
        .is_none_or(|rows| {
            rows.iter().all(|row| {
                row.get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|key| cache.join(format!("{key}.wav")).exists())
            })
        });
    if !options.force
        && earlier.get("fingerprint").and_then(Value::as_str) == Some(fingerprint.as_str())
        && earlier["quality"]["speech_spans"].is_array()
        && final_file.exists()
        && vtt.exists()
        && every_take_cached
    {
        return restore(&earlier, &final_file, &vtt, &manifest);
    }
    if earlier.as_object().is_some_and(|rows| !rows.is_empty()) {
        // An interrupted render must not look finished: only a complete render writes a fingerprint.
        let mut rows = earlier.clone();
        rows["fingerprint"] = Value::Null;
        write_json(&manifest, &rows)?;
    }
    let mut parts: Vec<(f64, Clip)> = Vec::new();
    let mut takes: Vec<Take> = Vec::new();
    let mut clock_now = LEAD_IN;
    let mut results: Vec<(Clip, Draft)> = Vec::new();
    let mut ahead: Option<Audio> = None;
    for i in 0..episode.lines.len() {
        let line = &episode.lines[i];
        let (engine, voice) = chosen.get(&line.speaker).cloned().ok_or_else(|| {
            PipelineError::Argument(format!("host {:?} has no voice", line.speaker))
        })?;
        let current = ahead.take();
        // The next line is spoken while this take is verified, as the Python render did.
        let (done, next) = tokio::join!(
            take(
                api,
                engines,
                &episode,
                i,
                &engine,
                &voice,
                &cache,
                options.max_takes,
                options.max_wer,
                current,
            ),
            speak_ahead(api, &episode, &chosen, engines, &cache, i + 1)
        );
        ahead = next?;
        let (clip, draft) = done?;
        if let Some(progress) = options.progress {
            let state = if draft.is_cached {
                "cached".to_owned()
            } else {
                format!("{} take(s), WER {:.0}%", draft.attempts, draft.wer * 100.0)
            };
            let total = episode.lines.len();
            let message = format!("Line {}/{total} ({}): {state}", i + 1, line.speaker);
            progress(i + 1, total, &message);
        }
        results.push((clip, draft));
    }
    for (i, line) in episode.lines.iter().enumerate() {
        let (engine, voice) = chosen.get(&line.speaker).cloned().ok_or_else(|| {
            PipelineError::Argument(format!("host {:?} has no voice", line.speaker))
        })?;
        let (clip, draft) = &results[i];
        let gap = gap_of(&episode, i) + line.pause;
        // The silence before the first line is the lead-in, already in the clock, and its pause.
        clock_now += if i == 0 { line.pause } else { gap };
        takes.push(Take {
            line: i,
            speaker: line.speaker.clone(),
            text: line.text.clone(),
            engine,
            voice,
            seed: draft.seed,
            attempts: draft.attempts,
            wer: draft.wer,
            heard: draft.heard.clone(),
            start: round_to(clock_now, 3),
            end: round_to(clock_now + clip.seconds(), 3),
            is_verified: draft.is_verified,
            is_cached: draft.is_cached,
            pace: draft.pace,
            heard_by: draft.heard_by.clone(),
            key: draft.key.clone(),
        });
        parts.push((gap, clip.clone()));
        clock_now += clip.seconds();
    }
    let mut joined_parts = parts.clone();
    joined_parts.push((TAIL, Clip::empty()));
    let joined = crate::audio::join(&joined_parts, crate::audio::RATE)?;
    let raw = out_dir.join("episode-raw.wav");
    crate::audio::write_wav(&raw, &joined)?;
    if let Some(progress) = options.progress {
        progress(
            episode.lines.len(),
            episode.lines.len(),
            "Mastering and judging the episode",
        );
    }
    // FFmpeg masters while the judge hears the raw mix: mastering changes only the loudness.
    let (mastering_file, mastered_file) = (raw.clone(), final_file.clone());
    let lufs = gates.target_lufs;
    let mastering = tokio::task::spawn_blocking(move || {
        crate::audio::master(
            &mastering_file,
            &mastered_file,
            lufs,
            -1.5,
            "96k",
            crate::audio::VOICE_CHAIN,
        )
    });
    let judge_cache = out_dir.join("judge");
    let (mastered, heard_parts) = tokio::join!(
        mastering,
        judge_lines(
            api,
            engines,
            &episode,
            &parts,
            &takes,
            &judge_cache,
            options.force
        )
    );
    mastered.map_err(|error| PipelineError::Argument(error.to_string()))??;
    let heard_parts = heard_parts?;
    let changed = changed_lines(&earlier, &takes);
    let review = if earlier
        .get("takes")
        .and_then(Value::as_array)
        .is_some_and(|rows| !rows.is_empty())
    {
        review_file(
            &joined,
            &parts,
            &changed,
            &out_dir.join("changes.mp3"),
            gates,
        )?
    } else {
        None
    };
    let names: BTreeMap<&str, &str> = episode
        .hosts
        .iter()
        .map(|host| (host.id.as_str(), host.name.as_str()))
        .collect();
    let mut cues = String::from("WEBVTT\n\n");
    for take in &takes {
        let name = names
            .get(take.speaker.as_str())
            .copied()
            .unwrap_or(take.speaker.as_str());
        cues.push_str(&format!(
            "{}\n{} --> {}\n<v {name}>{}\n\n",
            take.line + 1,
            vtt_time(take.start),
            vtt_time(take.end),
            take.text
        ));
    }
    crate::audio::write_atomic(&vtt, cues.as_bytes())?;
    let quality = measure(
        api,
        engines,
        Measure {
            audio_file: &final_file,
            episode: Some(&episode),
            reference: &script_text,
            gates,
            timeout: Duration::from_secs(3600),
            parts: &heard_parts,
            takes: &takes,
        },
    )
    .await?;
    // A judge part with no words is a failed judge call, so the next render must judge again.
    let is_judged = heard_parts.iter().all(|part| !part.heard.is_empty());
    let elapsed = started.elapsed().as_secs_f64();
    let manifest_value = json!({
        "title": episode.title,
        "script": episode.to_json(),
        "script_sha": sha(&[episode.to_json()]),
        "fingerprint": if is_judged { Value::String(fingerprint) } else { Value::Null },
        "voices": voices,
        "asr_engine": engines.asr,
        "judge_engine": engines.judge,
        "max_takes": options.max_takes,
        "max_wer": options.max_wer,
        "render_seconds": round_to(elapsed, 1),
        "changed": changed,
        "review": review.as_ref().map(|path| path.display().to_string()),
        "takes": takes,
        "quality": quality,
    });
    write_json(&manifest, &manifest_value)?;
    Ok(Render {
        audio: final_file,
        transcript: vtt,
        manifest,
        retakes: takes
            .iter()
            .filter(|take| !take.is_cached)
            .map(|take| take.attempts - 1)
            .sum(),
        unverified: takes
            .iter()
            .filter(|take| !take.is_verified)
            .map(|take| take.line)
            .collect(),
        takes,
        render_seconds: round_to(elapsed, 1),
        quality,
        changed,
        review,
        is_skipped: false,
    })
}

/// Let the judge hear the mix in parts of whole lines, and reuse each part that it heard before.
async fn judge_lines<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    _episode: &Episode,
    parts: &[(f64, Clip)],
    takes: &[Take],
    cache: &Path,
    force: bool,
) -> Result<Vec<JudgePart>, PipelineError> {
    std::fs::create_dir_all(cache)?;
    let engine = &engines.judge;
    let mut rows = Vec::new();
    for (first, last) in judge_spans(takes) {
        let mut pieces: Vec<(f64, Clip)> = vec![(JUDGE_PAD, parts[first].1.clone())];
        pieces.extend(parts[first + 1..=last].iter().cloned());
        pieces.push((JUDGE_PAD, Clip::empty()));
        let clip = crate::audio::pad(
            &crate::audio::join(&pieces, crate::audio::RATE)?,
            MIN_HEARD_SECONDS,
        );
        let wav = crate::audio::encode_wav(&clip);
        let path = cache.join(format!("{}.json", sha_engine_wav(engine, &wav)));
        let saved = if force { json!({}) } else { read_json(&path) };
        let cached = serde_json::from_value::<Transcription>(saved).ok();
        let is_cached = cached.is_some();
        let result = if let Some(result) = cached {
            result
        } else {
            let result = judge(api, engine, &clip, Duration::from_secs(3600)).await?;
            if !result.text.is_empty() {
                write_json(&path, &json!(result))?;
            }
            result
        };
        let heard = result.text;
        rows.push(JudgePart {
            speech_spans: episode_spans(result.speech_spans, takes[first].start, takes[last].end),
            first_line: first,
            last_line: last,
            start: takes[first].start,
            end: takes[last].end,
            heard,
            reference_words: 0,
            errors: 0,
            wer: 0.0,
            is_cached,
        });
    }
    Ok(rows)
}

/// Write the changed lines, each with one second before it, to `target`; remove an old file when none changed.
fn review_file(
    joined: &Clip,
    parts: &[(f64, Clip)],
    changed: &[usize],
    target: &Path,
    gates: Gates,
) -> Result<Option<PathBuf>, PipelineError> {
    if changed.is_empty() {
        let _ = std::fs::remove_file(target);
        return Ok(None);
    }
    let rate = joined.rate;
    let mut bounds = Vec::new();
    let mut at: usize = 0;
    for (gap, clip) in parts {
        at += (gap * f64::from(rate)) as usize;
        bounds.push((at, at + clip.samples.len()));
        at += clip.samples.len();
    }
    let mut pieces: Vec<(f64, Clip)> = Vec::new();
    let mut run: Vec<usize> = vec![changed[0]];
    let mut queue: Vec<Option<usize>> = changed[1..].iter().copied().map(Some).collect();
    queue.push(None);
    for next in queue {
        if let Some(line) = next
            && line == run[run.len() - 1] + 1
        {
            run.push(line);
            continue;
        }
        let start = bounds[run[0]]
            .0
            .saturating_sub((REVIEW_LEAD * f64::from(rate)) as usize);
        let end = (bounds[run[run.len() - 1]].1 + (REVIEW_TAIL * f64::from(rate)) as usize)
            .min(joined.samples.len());
        let gap = if pieces.is_empty() { 0.0 } else { REVIEW_GAP };
        pieces.push((
            gap,
            Clip {
                rate,
                samples: joined.samples[start..end].to_vec(),
            },
        ));
        run = next.map_or_else(Vec::new, |line| vec![line]);
    }
    let stem = target
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    let wav = target.with_file_name(format!("{stem}-raw.wav"));
    crate::audio::write_wav(&wav, &crate::audio::join(&pieces, rate)?)?;
    let result = crate::audio::master(
        &wav,
        target,
        gates.target_lufs,
        -1.5,
        "96k",
        crate::audio::VOICE_CHAIN,
    );
    let _ = std::fs::remove_file(&wav);
    result?;
    Ok(Some(target.to_path_buf()))
}

/// What one measurement needs.
pub struct Measure<'a> {
    pub audio_file: &'a Path,
    pub episode: Option<&'a Episode>,
    pub reference: &'a str,
    pub gates: Gates,
    pub timeout: Duration,
    /// The judge parts of a render; empty when the file comes from another producer.
    pub parts: &'a [JudgePart],
    /// The takes of a render; empty when the file comes from another producer.
    pub takes: &'a [Take],
}

/// The words of a judge part near the place of `line`, found by word position.
fn excerpt(episode: &Episode, part: &JudgePart, line: usize) -> String {
    let counts: Vec<usize> = (part.first_line..=part.last_line)
        .map(|i| word_count(&episode.lines[i].text))
        .collect();
    let before: usize = counts[..line - part.first_line].iter().sum();
    let words: Vec<&str> = part.heard.split_whitespace().collect();
    let scale = words.len() as f64 / (counts.iter().sum::<usize>().max(1)) as f64;
    let start = ((before as f64 * scale) as usize).saturating_sub(3);
    let end = ((before + counts[line - part.first_line]) as f64 * scale) as usize + 3;
    words[start.min(words.len())..end.min(words.len())].join(" ")
}

#[expect(
    clippy::too_many_arguments,
    reason = "one fact needs the judge, the takes and the script"
)]
fn fact_check(
    fact: &str,
    said: &str,
    heard: &str,
    episode: Option<&Episode>,
    parts: &[JudgePart],
    takes: &[Take],
    engines: &Engines,
    language: &str,
    names: &BTreeSet<String>,
) -> FactCheck {
    let mut heard_by = Vec::new();
    if fact_heard_with(fact, heard, 0.2, language, names)
        || fact_heard_with(said, heard, 0.2, language, names)
    {
        heard_by.push(format!("mix:{}", engines.judge));
    }
    let Some(episode) = episode else {
        return FactCheck {
            fact: fact.to_owned(),
            heard_by,
            line: None,
            start: None,
            end: None,
            judge_heard: String::new(),
            take_heard: String::new(),
        };
    };
    let lines: Vec<usize> = episode
        .lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            fact_heard_with(fact, &line.text, 0.2, language, names)
                || fact_heard_with(said, &episode.spoken(&line.text), 0.2, language, names)
        })
        .map(|(i, _)| i)
        .collect();
    if lines.is_empty() {
        return FactCheck {
            fact: fact.to_owned(),
            heard_by,
            line: None,
            start: None,
            end: None,
            judge_heard: String::new(),
            take_heard: String::new(),
        };
    }
    let mut line = lines[0];
    for candidate in &lines {
        let Some(take) = takes.get(*candidate) else {
            continue;
        };
        if fact_heard_with(fact, &take.heard, 0.2, language, names)
            || fact_heard_with(said, &take.heard, 0.2, language, names)
        {
            let by = if take.heard_by.is_empty() {
                engines.asr.clone()
            } else {
                take.heard_by.clone()
            };
            heard_by.push(format!("take:{by}"));
            line = *candidate;
            break;
        }
    }
    let take = takes.get(line);
    let part = parts
        .iter()
        .find(|part| part.first_line <= line && line <= part.last_line);
    FactCheck {
        fact: fact.to_owned(),
        heard_by,
        line: Some(line),
        start: take.map(|take| take.start),
        end: take.map(|take| take.end),
        judge_heard: part.map_or_else(String::new, |part| excerpt(episode, part, line)),
        take_heard: take.map(|take| take.heard.clone()).unwrap_or_default(),
    }
}

/// Measure finished audio against its script and list the gates that failed.
pub async fn measure<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    request: Measure<'_>,
) -> Result<Quality, PipelineError> {
    let Measure {
        audio_file,
        episode,
        reference,
        gates,
        timeout,
        parts,
        takes,
    } = request;
    let language = episode.map_or("en", |episode| episode.language.as_str());
    let facts: Vec<(String, String)> = episode.map_or_else(Vec::new, |episode| {
        episode
            .critical_facts
            .iter()
            .map(|fact| (fact.clone(), episode.spoken(fact)))
            .collect()
    });
    let names = script_names(episode);
    let clip = crate::audio::decode_file(audio_file, 16_000)?;
    let mut judged: Vec<JudgePart> = Vec::new();
    let (errors, words, heard, speech_spans);
    if !parts.is_empty()
        && let Some(episode) = episode
    {
        for row in parts {
            let text: String = episode.lines[row.first_line..=row.last_line]
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<&str>>()
                .join("\n");
            let found = errors_of(episode, &row.heard, &text);
            judged.push(JudgePart {
                reference_words: found.reference_words,
                errors: found.errors(),
                wer: round_to(found.wer(), 4),
                ..row.clone()
            });
        }
        errors = judged.iter().map(|part| part.errors).sum();
        words = judged.iter().map(|part| part.reference_words).sum();
        speech_spans = judged
            .iter_mut()
            .flat_map(|part| std::mem::take(&mut part.speech_spans))
            .collect();
        heard = judged
            .iter()
            .map(|part| part.heard.as_str())
            .collect::<Vec<&str>>()
            .join(" ");
    } else {
        let result = judge(api, &engines.judge, &clip, timeout).await?;
        speech_spans = result.speech_spans;
        let transcript = result.text;
        let found: WordErrors = match episode {
            Some(episode) => errors_of(episode, &transcript, reference),
            None => word_errors(reference, &transcript, language),
        };
        errors = found.errors();
        words = found.reference_words;
        heard = transcript;
    }
    let mut checks: Vec<FactCheck> = facts
        .iter()
        .map(|(fact, said)| {
            fact_check(
                fact, said, &heard, episode, &judged, takes, engines, language, &names,
            )
        })
        .collect();
    if checks.iter().any(|check| !check.is_heard())
        && takes.is_empty()
        && engines.asr != engines.judge
    {
        // Without takes, the ASR engine hears the whole file once more as the second opinion.
        let second = judge(api, &engines.asr, &clip, timeout).await?.text;
        for (check, (_, said)) in checks.iter_mut().zip(facts.iter()) {
            if check.is_heard() {
                continue;
            }
            if fact_heard_with(&check.fact, &second, 0.2, language, &names)
                || fact_heard_with(said, &second, 0.2, language, &names)
            {
                check.heard_by = vec![format!("file:{}", engines.asr)];
            }
        }
    }
    let missing: Vec<String> = checks
        .iter()
        .filter(|check| !check.is_heard())
        .map(|check| check.fact.clone())
        .collect();
    let loud = crate::audio::measure(audio_file)?;
    let pauses = crate::audio::silences(&clip, -40.0, 1.0);
    let seconds = clip.seconds();
    let wpm = if seconds > 0.0 {
        word_count(reference) as f64 / (seconds / 60.0)
    } else {
        0.0
    };
    let longest = pauses.iter().map(|(_, length)| *length).fold(0.0, f64::max);
    let clipped =
        crate::audio::clipped_samples(&crate::audio::decode_file(audio_file, crate::audio::RATE)?);
    // The report and the failure message show the same rounded value.
    let wer = round_to(errors as f64 / words.max(1) as f64, 4);
    let recall = if facts.is_empty() {
        1.0
    } else {
        (facts.len() - missing.len()) as f64 / facts.len() as f64
    };
    let candidates = [
        (
            wer <= gates.max_wer,
            format!(
                "WER {:.1}% is above {:.0}%",
                wer * 100.0,
                gates.max_wer * 100.0
            ),
        ),
        (
            recall >= gates.min_fact_recall,
            format!("{} critical fact(s) not heard", missing.len()),
        ),
        (
            (loud.lufs - gates.target_lufs).abs() <= gates.lufs_tolerance,
            format!(
                "loudness {:.1} LUFS is outside {}±{}",
                loud.lufs, gates.target_lufs, gates.lufs_tolerance
            ),
        ),
        (
            loud.true_peak <= gates.max_true_peak,
            format!(
                "true peak {:.1} dBTP is above {}",
                loud.true_peak, gates.max_true_peak
            ),
        ),
        (
            gates.min_wpm <= wpm && wpm <= gates.max_wpm,
            format!(
                "pace {wpm:.0} words/min is outside {}-{}",
                gates.min_wpm, gates.max_wpm
            ),
        ),
        (
            longest <= gates.max_pause,
            format!(
                "a pause of {longest:.1} s is longer than {}",
                gates.max_pause
            ),
        ),
        (
            clipped <= gates.max_clipped,
            format!("{clipped} clipped samples"),
        ),
    ];
    let failures: Vec<String> = candidates
        .into_iter()
        .filter(|(passed, _)| !passed)
        .map(|(_, message)| message)
        .collect();
    Ok(Quality {
        speech_spans,
        wer,
        reference_words: words,
        facts_heard: facts.len() - missing.len(),
        facts_total: facts.len(),
        missing_facts: missing,
        lufs: loud.lufs,
        true_peak: loud.true_peak,
        lra: loud.lra,
        seconds: round_to(seconds, 2),
        words_per_minute: round_to(wpm, 1),
        longest_pause: round_to(longest, 2),
        long_pauses: pauses.iter().filter(|(_, length)| *length > 1.5).count(),
        clipped_samples: clipped,
        failures,
        transcript: heard,
        facts: checks,
        parts: judged,
    })
}

/// Measure finished audio from any producer against its script, and list the failed gates.
pub async fn evaluate<S: SpeechApi>(
    api: &S,
    engines: &Engines,
    audio_file: &Path,
    script: &Value,
    gates: Gates,
    timeout: Duration,
) -> Result<Quality, PipelineError> {
    let plain = match script {
        Value::String(text) if !text.trim_start().starts_with('{') && !expand(text).exists() => {
            Some(text.clone())
        }
        _ => None,
    };
    let episode = if plain.is_none() {
        Some(load_episode(script)?)
    } else {
        None
    };
    let reference = match (&episode, &plain) {
        (Some(episode), _) => episode.text(),
        (None, Some(text)) => text.clone(),
        (None, None) => String::new(),
    };
    measure(
        api,
        engines,
        Measure {
            audio_file,
            episode: episode.as_ref(),
            reference: &reference,
            gates,
            timeout,
            parts: &[],
            takes: &[],
        },
    )
    .await
}

#[cfg(test)]
mod parity {
    use super::*;
    use serde_json::json;

    #[test]
    fn intervals_follow_a_moved_judge_part_without_its_padding() {
        let spans = vec![
            SpeechSpan {
                start_ms: 0,
                end_ms: 100,
            },
            SpeechSpan {
                start_ms: 150,
                end_ms: 1500,
            },
        ];
        assert_eq!(
            episode_spans(spans, 3.5, 4.5),
            vec![SpeechSpan {
                start_ms: 3500,
                end_ms: 4500
            }]
        );
    }

    #[test]
    fn cache_keys_match_the_python_ones() {
        // The values come from `hashlib.sha256(json.dumps(parts, sort_keys=True).encode()).hexdigest()[:20]`,
        // so a take that the Python podcaster cached is found again.
        assert_eq!(
            sha(&[
                json!("supertonic-local"),
                json!("M1"),
                json!("Salt moved kingdoms."),
                json!(12345),
                json!("gigaam-local")
            ]),
            "ef78f45c8f9d857cd584"
        );
        assert_eq!(
            sha(&[
                json!("supertonic-local"),
                json!("M1"),
                json!("Salt moved kingdoms."),
                json!(7919),
                json!("gigaam-local")
            ]),
            "ca63d04fac7e4eb76ce4"
        );
        // Sorted keys and ", " separators, as Python wrote them.
        assert_eq!(
            python_json(&json!({"title": "The Salt Road", "n": 1})),
            "{\"n\": 1, \"title\": \"The Salt Road\"}"
        );
        assert_eq!(sha(&[json!({"n": 1})]).len(), 20);
        assert_eq!(
            sha_engine_wav("gigaam-local", b"RIFF"),
            "e0cb5c2f3809e99f3cf4"
        );
    }
    #[test]
    fn a_position_seeded_take_moves_to_its_new_key() {
        let cache =
            std::env::temp_dir().join(format!("vis-podcaster-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).expect("temp cache");
        let engine = "supertonic-local";
        let voice = "M1";
        let spoken = "Salt moved kingdoms.";
        let legacy = 7919;
        let seed = 12345;
        let old = sha(&[
            json!(engine),
            json!(voice),
            json!(spoken),
            json!(legacy),
            json!("gigaam-local"),
        ]);
        std::fs::write(cache.join(format!("{old}.wav")), b"RIFF").expect("old wav");
        std::fs::write(
            cache.join(format!("{old}.json")),
            r#"{"seed": 7919, "heard": "salt moved kingdoms"}"#,
        )
        .expect("old json");
        let key = take_key(&cache, engine, voice, spoken, seed, legacy, "gigaam-local");
        assert_eq!(key, "ef78f45c8f9d857cd584");
        assert_eq!(
            std::fs::read(cache.join(format!("{key}.wav"))).expect("new wav"),
            b"RIFF"
        );
        assert!(cache.join(format!("{key}.json")).exists());
        assert!(
            cache.join(format!("{old}.wav")).exists(),
            "the old take stays, so an older podcaster still reads it"
        );
        // A second call finds the new key and copies nothing again.
        assert_eq!(
            take_key(&cache, engine, voice, spoken, seed, legacy, "gigaam-local"),
            key
        );
        let _ = std::fs::remove_dir_all(&cache);
    }
}
