//! Series tools: join chapter renders into one audiobook and check the scripts of a series together.

use crate::audio::{self, Clip, Loudness, RATE};
use crate::music;
use crate::pipeline::PipelineError;
use crate::script::{Episode, expand, load_episode};
use crate::text::tokens;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

const ENCODE_TIMEOUT: u64 = 1_800;
const SAME_WORDS: usize = 4;

/// One chapter of a book. `start` and `end` are seconds on the book timeline; `source` is the render folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub start: f64,
    pub end: f64,
    pub source: PathBuf,
}

/// The result of `assemble`: the audio file, its WebVTT transcript, the chapters and the measured loudness.
#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    pub audio: PathBuf,
    pub transcript: PathBuf,
    pub chapters: Vec<Chapter>,
    pub seconds: f64,
    pub loudness: Loudness,
}

impl fmt::Display for Book {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self
            .audio
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        write!(
            f,
            "{name}: {} chapters, {}, {:.1} LUFS, true peak {:.1} dBTP",
            self.chapters.len(),
            hms(self.seconds),
            self.loudness.lufs,
            self.loudness.true_peak
        )
    }
}

fn hms(seconds: f64) -> String {
    let total = seconds.round() as i64;
    let (hours, rest) = (total / 3600, total % 3600);
    format!("{hours}:{:02}:{:02}", rest / 60, rest % 60)
}

fn vtt_time(seconds: f64) -> String {
    let millis = (seconds * 1000.0).round() as i64;
    let (hours, rest) = (millis / 3_600_000, millis % 3_600_000);
    format!(
        "{hours:02}:{:02}:{:02}.{:03}",
        rest / 60_000,
        (rest % 60_000) / 1000,
        rest % 1000
    )
}

fn parse_vtt_time(text: &str) -> f64 {
    let first = text.split_whitespace().next().unwrap_or_default();
    let parts: Vec<&str> = first.split(':').collect();
    let seconds: f64 = parts
        .last()
        .and_then(|last| last.parse().ok())
        .unwrap_or(0.0);
    let minutes: f64 = if parts.len() >= 2 {
        parts[parts.len() - 2].parse().unwrap_or(0.0)
    } else {
        0.0
    };
    let hours: f64 = if parts.len() > 2 {
        parts[parts.len() - 3].parse().unwrap_or(0.0)
    } else {
        0.0
    };
    seconds + 60.0 * minutes + 3600.0 * hours
}

/// The (start, end, text) of each cue of a render, from its VTT or else from its manifest takes.
fn cues(folder: &Path, manifest: &Value) -> Vec<(f64, f64, String)> {
    for name in ["episode.vtt", "transcript.vtt"] {
        let path = folder.join(name);
        if path.is_file() {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let mut cues = Vec::new();
            for block in text.replace("\r\n", "\n").split("\n\n") {
                let rows: Vec<&str> = block.lines().filter(|row| !row.trim().is_empty()).collect();
                for (i, row) in rows.iter().enumerate() {
                    if let Some((start, end)) = row.split_once("-->") {
                        cues.push((
                            parse_vtt_time(start),
                            parse_vtt_time(end),
                            rows[i + 1..].join("\n"),
                        ));
                        break;
                    }
                }
            }
            return cues;
        }
    }
    manifest
        .get("takes")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some((
                        row.get("start")?.as_f64()?,
                        row.get("end")?.as_f64()?,
                        row.get("text")?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The render folder and its manifest, checked for a finished render.
fn render_of(item: &Path, number: usize) -> Result<(PathBuf, Value), PipelineError> {
    let path = expand(&item.to_string_lossy());
    let (folder, manifest) = if path.extension().is_some_and(|suffix| suffix == "json") {
        (
            path.parent().map(Path::to_path_buf).unwrap_or_default(),
            path.clone(),
        )
    } else {
        (path.clone(), path.join("manifest.json"))
    };
    if !manifest.is_file() {
        return Err(PipelineError::Argument(format!(
            "chapter {number} ({}): manifest.json is missing; render the chapter first",
            folder.display()
        )));
    }
    let mut data: Value = serde_json::from_str(&std::fs::read_to_string(&manifest)?)
        .map_err(|error| PipelineError::Argument(format!("chapter {number}: {error}")))?;
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Chapter {number}"));
    data["title"] = Value::String(title.clone());
    // A render writes its fingerprint when it ends and its judge heard each part.
    if let Some(fingerprint) = data.get("fingerprint")
        && fingerprint.is_null()
    {
        return Err(PipelineError::Argument(format!(
            "chapter {number} {title:?} ({}): the render did not end, or its judge heard nothing; render the chapter again",
            folder.display()
        )));
    }
    if !folder.join("episode-raw.wav").is_file() {
        return Err(PipelineError::Argument(format!(
            "chapter {number} {title:?} ({}): episode-raw.wav is missing; render the chapter again",
            folder.display()
        )));
    }
    Ok((folder, data))
}

/// The options of `assemble`.
#[derive(Debug, Clone)]
pub struct Assemble {
    pub gap: f64,
    pub lufs: f64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub titles: Option<Vec<String>>,
    pub music: Option<Value>,
    pub speed: f64,
    pub timeout: u64,
}

impl Default for Assemble {
    fn default() -> Self {
        Self {
            gap: 1.6,
            lufs: -16.0,
            title: None,
            artist: None,
            titles: None,
            music: None,
            speed: 1.0,
            timeout: ENCODE_TIMEOUT,
        }
    }
}

/// The book format that the suffix selects.
fn format_of(out: &Path) -> Result<(&'static str, Vec<&'static str>), PipelineError> {
    match out
        .extension()
        .map(|suffix| suffix.to_string_lossy().to_lowercase())
        .as_deref()
    {
        Some("mp3") => Ok((
            "mp3",
            vec!["-c:a", "libmp3lame", "-b:a", "96k", "-id3v2_version", "3"],
        )),
        Some("m4b") | Some("m4a") => Ok((
            "mp4",
            vec!["-c:a", "aac", "-b:a", "80k", "-movflags", "+faststart"],
        )),
        _ => Err(PipelineError::Argument(format!(
            "unsupported book type {:?}; use .mp3, .m4b or .m4a",
            out.extension()
                .map(|suffix| suffix.to_string_lossy().into_owned())
        ))),
    }
}

/// Where the mixed samples go before the header has its length.
struct Mixer {
    file: std::fs::File,
    frames: usize,
}

impl Mixer {
    fn new(path: &Path) -> Result<Self, PipelineError> {
        Ok(Self {
            file: std::fs::File::create(path)?,
            frames: 0,
        })
    }

    /// Add `samples`, mixing the start of `overlay` over them and keeping the rest.
    fn push(&mut self, samples: &[i16], overlay: &mut Vec<i16>) -> Result<(), PipelineError> {
        let mut out = Vec::with_capacity(samples.len());
        let mixed = samples.len().min(overlay.len());
        for i in 0..mixed {
            out.push(
                i32::from(samples[i])
                    .saturating_add(i32::from(overlay[i]))
                    .clamp(-32768, 32767) as i16,
            );
        }
        out.extend_from_slice(&samples[mixed..]);
        overlay.drain(..mixed);
        self.write(&out)
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), PipelineError> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        self.file.write_all(&bytes)?;
        self.frames += samples.len();
        Ok(())
    }
}

/// Join chapter renders, in order, into one audiobook file with chapter marks.
pub fn assemble(
    renders: &[PathBuf],
    out_file: &Path,
    options: &Assemble,
) -> Result<Book, PipelineError> {
    let (muxer, codec) = format_of(out_file)?;
    if renders.is_empty() {
        return Err(PipelineError::Argument(
            "renders is empty; give at least one render folder".to_owned(),
        ));
    }
    if options.gap < 0.0 {
        return Err(PipelineError::Argument(format!(
            "gap must be zero or more seconds, not {}",
            options.gap
        )));
    }
    if !(0.5..=2.0).contains(&options.speed) {
        return Err(PipelineError::Argument(format!(
            "speed must be from 0.5 to 2.0, not {}",
            options.speed
        )));
    }
    let chain = if (options.speed - 1.0).abs() < f64::EPSILON {
        audio::VOICE_CHAIN.to_owned()
    } else {
        format!("{},atempo={:0.6}", audio::VOICE_CHAIN, options.speed)
    };
    let mut items = Vec::new();
    for (i, render) in renders.iter().enumerate() {
        items.push(render_of(render, i + 1)?);
    }
    if let Some(titles) = &options.titles
        && titles.len() != items.len()
    {
        return Err(PipelineError::Argument(format!(
            "titles has {} names for {} renders; give one for each render",
            titles.len(),
            items.len()
        )));
    }
    let title = options.title.clone().unwrap_or_else(|| {
        items[0]
            .1
            .get("script")
            .and_then(|script| script.get("show"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    });
    if let Some(parent) = out_file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let work = std::env::temp_dir().join(format!("vis-podcaster-book-{}", std::process::id()));
    std::fs::create_dir_all(&work)?;
    let gap_frames = (options.gap * f64::from(RATE)) as usize;
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut vtt = String::from("WEBVTT\n\n");
    let mut cue_number = 1;
    let score = music::resolve(options.music.as_ref(), &work.join("music"), &title)?;
    let theme = match &score {
        Some(score) => score
            .theme
            .as_ref()
            .map(|path| music_clip(path, &work.join("theme.wav"), options.lufs + score.level))
            .transpose()?,
        None => None,
    };
    let sting = match &score {
        Some(score) => score
            .sting
            .as_ref()
            .map(|path| music_clip(path, &work.join("sting.wav"), options.lufs + score.level))
            .transpose()?,
        None => None,
    };
    let pcm = work.join("book.pcm");
    let mut mixer = Mixer::new(&pcm)?;
    let mut overlay: Vec<i16> = Vec::new();
    let mut clock: usize = 0;
    for (i, (folder, manifest)) in items.iter().enumerate() {
        let mastered = work.join(format!("{i:03}.wav"));
        audio::master(
            &folder.join("episode-raw.wav"),
            &mastered,
            options.lufs,
            -1.5,
            "96k",
            &chain,
        )?;
        let chapter = audio::decode_file(&mastered, RATE)?;
        let mut start = clock;
        if i > 0 {
            let mut fill = music::between(sting.as_deref(), gap_frames);
            mixer.push(&fill.clone(), &mut overlay)?;
            fill.clear();
            clock += gap_frames;
            start = clock;
        } else if let (Some(theme), Some(score)) = (&theme, &score) {
            // The first word comes at the end of the lead; the theme goes on under it.
            let voice = first_voice(&chapter);
            let raise = (score.lead * f64::from(RATE)) as usize;
            let offset = raise.saturating_sub(voice).min(theme.len());
            overlay = music::opening(theme, offset + voice, score.bed);
            overlay.drain(..offset);
            clock += offset;
            start = clock;
        }
        mixer.push(&chapter.samples, &mut overlay)?;
        clock += chapter.samples.len();
        let begin = start as f64 / f64::from(RATE);
        let end = clock as f64 / f64::from(RATE);
        let name = options
            .titles
            .as_ref()
            .and_then(|titles| titles.get(i).cloned())
            .unwrap_or_else(|| {
                manifest
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            });
        vtt.push_str(&format!("NOTE {}\n\n", name.replace("-->", "->")));
        for (cue_start, cue_end, text) in cues(folder, manifest) {
            let a = begin + (cue_start / options.speed).min(end - begin);
            let b = begin + (cue_end / options.speed).min(end - begin);
            vtt.push_str(&format!(
                "{cue_number}\n{} --> {}\n{text}\n\n",
                vtt_time(a),
                vtt_time(b)
            ));
            cue_number += 1;
        }
        chapters.push(Chapter {
            title: name,
            start: if i == 0 { 0.0 } else { begin },
            end,
            source: folder.clone(),
        });
    }
    if let (Some(theme), Some(score)) = (&theme, &score) {
        let mut tail = music::closing(theme, score.outro);
        mixer.push(&tail.clone(), &mut overlay)?;
        tail.clear();
        clock += tail.len();
        if let Some(last) = chapters.last_mut() {
            last.end = clock as f64 / f64::from(RATE);
        }
    }
    if !overlay.is_empty() {
        mixer.push(&vec![0; overlay.len()], &mut Vec::new())?;
    }
    drop(mixer);
    let frames = std::fs::metadata(&pcm)?.len() / 2;
    let joined = work.join("book.wav");
    write_wav_from_pcm(&joined, &pcm, frames as usize)?;
    // The gap after a chapter belongs to it, so the chapter marks leave no hole.
    let starts: Vec<f64> = chapters.iter().map(|chapter| chapter.start).collect();
    for (k, chapter) in chapters.iter_mut().enumerate() {
        chapter.end = starts.get(k + 1).copied().unwrap_or(chapter.end);
    }
    let mut meta = vec![
        ";FFMETADATA1".to_owned(),
        "genre=Podcast".to_owned(),
        "comment=Produced with Vis podcaster".to_owned(),
    ];
    if !title.is_empty() {
        meta.push(format!("title={}", escape_meta(&title)));
        meta.push(format!("album={}", escape_meta(&title)));
    }
    if let Some(artist) = &options.artist {
        meta.push(format!("artist={}", escape_meta(artist)));
    }
    for chapter in &chapters {
        meta.push("[CHAPTER]".to_owned());
        meta.push("TIMEBASE=1/1000".to_owned());
        meta.push(format!("START={}", (chapter.start * 1000.0).round() as i64));
        meta.push(format!("END={}", (chapter.end * 1000.0).round() as i64));
        meta.push(format!("title={}", escape_meta(&chapter.title)));
    }
    let meta_file = work.join("chapters.ffmeta");
    std::fs::write(&meta_file, format!("{}\n", meta.join("\n")))?;
    let name = out_file
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let part = out_file.with_file_name(format!(".{name}.part"));
    let mut args: Vec<String> = vec![
        "-y".to_owned(),
        "-i".to_owned(),
        joined.display().to_string(),
        "-i".to_owned(),
        meta_file.display().to_string(),
        "-map".to_owned(),
        "0:a".to_owned(),
        "-map_metadata".to_owned(),
        "1".to_owned(),
        "-map_chapters".to_owned(),
        "1".to_owned(),
    ];
    args.extend(codec.iter().map(|word| (*word).to_owned()));
    args.extend([
        "-flags".to_owned(),
        "+bitexact".to_owned(),
        "-fflags".to_owned(),
        "+bitexact".to_owned(),
        "-f".to_owned(),
        muxer.to_owned(),
        part.display().to_string(),
    ]);
    if let Err(error) = audio::run(&args, None) {
        let _ = std::fs::remove_file(&part);
        return Err(PipelineError::Audio(error));
    }
    std::fs::rename(&part, out_file)?;
    let seconds = chapters.last().map_or(0.0, |chapter| chapter.end);
    let transcript = out_file.with_extension("vtt");
    write_text(&transcript, &vtt)?;
    let mut rows = Vec::new();
    if !title.is_empty() {
        rows.push(format!("# {title}"));
        rows.push(String::new());
    }
    rows.push("| Start | Chapter |".to_owned());
    rows.push("| --- | --- |".to_owned());
    for chapter in &chapters {
        rows.push(format!(
            "| {} | {} |",
            hms(chapter.start),
            chapter.title.replace('|', "/")
        ));
    }
    let rows = format!("{}\n\nTotal: {}\n", rows.join("\n"), hms(seconds));
    let stem = out_file
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    write_text(
        &out_file.with_file_name(format!("{stem}.chapters.md")),
        &rows,
    )?;
    let _ = std::fs::remove_dir_all(&work);
    let loudness = audio::measure(out_file)?;
    Ok(Book {
        audio: out_file.to_path_buf(),
        transcript,
        chapters,
        seconds,
        loudness,
    })
}

/// A music file as samples at the book rate, with the loudness `lufs`.
fn music_clip(path: &Path, out: &Path, lufs: f64) -> Result<Vec<i16>, PipelineError> {
    audio::master(path, out, lufs, -1.5, "96k", "")?;
    Ok(audio::decode_file(out, RATE)?.samples)
}

/// The first frame above -45 dBFS in the first ten seconds.
fn first_voice(clip: &Clip) -> usize {
    let limit = (10.0 * f64::from(RATE)) as usize;
    let head = Clip {
        rate: clip.rate,
        samples: clip.samples[..clip.samples.len().min(limit)].to_vec(),
    };
    audio::frame_levels(&head)
        .iter()
        .position(|db| *db > -45.0)
        .unwrap_or(0)
        * (audio::FRAME * f64::from(RATE)) as usize
}

fn escape_meta(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(character, '=' | ';' | '#' | '\\' | '\n') {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn write_text(path: &Path, text: &str) -> Result<(), PipelineError> {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let tmp = path.with_file_name(format!(".{name}.part"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Put a WAV header in front of the mixed PCM file.
fn write_wav_from_pcm(wav: &Path, pcm: &Path, frames: usize) -> Result<(), PipelineError> {
    let data = frames * 2;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&u32::try_from(36 + data).unwrap_or(0).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&RATE.to_le_bytes());
    header.extend_from_slice(&(RATE * 2).to_le_bytes());
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&u32::try_from(data).unwrap_or(0).to_le_bytes());
    let out = wav.to_path_buf();
    let mut file = std::fs::File::create(&out)?;
    file.write_all(&header)?;
    let mut input = std::fs::File::open(pcm)?;
    std::io::copy(&mut input, &mut file)?;
    Ok(())
}

/// One problem that spans episodes. `episodes` holds the titles of the episodes it touches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesIssue {
    pub kind: String,
    pub episodes: Vec<String>,
    pub message: String,
}

impl fmt::Display for SeriesIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}

/// The result of `check_series`. The series passes when it has no issues.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeriesReport {
    pub issues: Vec<SeriesIssue>,
}

impl SeriesReport {
    /// Whether the series has no issues.
    #[must_use]
    pub fn is_passed(&self) -> bool {
        self.issues.is_empty()
    }
}

impl fmt::Display for SeriesReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_passed() {
            return write!(f, "Series check passed: no issues.");
        }
        let rows: Vec<String> = self
            .issues
            .iter()
            .map(|issue| format!("- {issue}"))
            .collect();
        write!(
            f,
            "Series check found {} issue(s):\n{}",
            self.issues.len(),
            rows.join("\n")
        )
    }
}

fn quoted(titles: &[String]) -> String {
    let names: Vec<String> = titles.iter().map(|title| format!("\"{title}\"")).collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        _ => format!(
            "{} and {}",
            names[..names.len() - 1].join(", "),
            names[names.len() - 1]
        ),
    }
}

/// Find first lines that start alike, and last lines that start or end alike, such as one sign-off.
fn same_words(episodes: &[Episode], kind: &str) -> Vec<SeriesIssue> {
    let which = if kind == "opener" { "first" } else { "last" };
    let mut issues = Vec::new();
    let mut found: Vec<Vec<String>> = Vec::new();
    let ends: &[&str] = if kind == "closer" {
        &["start", "end"]
    } else {
        &["start"]
    };
    for end in ends {
        let mut groups: BTreeMap<Vec<String>, Vec<(&Episode, Vec<String>)>> = BTreeMap::new();
        for episode in episodes {
            let line = if kind == "opener" {
                episode.lines.first()
            } else {
                episode.lines.last()
            };
            let Some(line) = line else {
                continue;
            };
            let mut words = tokens(&line.text, &episode.language);
            if *end == "end" {
                words.reverse();
            }
            if words.len() >= SAME_WORDS {
                groups
                    .entry(words[..SAME_WORDS].to_vec())
                    .or_default()
                    .push((episode, words));
            }
        }
        for group in groups.values() {
            let titles: Vec<String> = group
                .iter()
                .map(|(episode, _)| episode.title.clone())
                .collect();
            // Two equal lines start and end alike: one issue tells it.
            if group.len() < 2 || found.contains(&titles) {
                continue;
            }
            found.push(titles.clone());
            let mut shared = group[0].1.clone();
            for (_, words) in &group[1..] {
                let at = shared
                    .iter()
                    .zip(words.iter())
                    .position(|(a, b)| a != b)
                    .unwrap_or_else(|| shared.len().min(words.len()));
                shared.truncate(at);
            }
            if *end == "end" {
                shared.reverse();
            }
            issues.push(SeriesIssue {
                kind: kind.to_owned(),
                episodes: titles.clone(),
                message: format!(
                    "{} {end} their {which} line with the same words \"{}\"; write a different {which} line for each episode.",
                    quoted(&titles),
                    shared.join(" ")
                ),
            });
        }
    }
    issues
}

fn pronunciations(episodes: &[Episode]) -> Vec<SeriesIssue> {
    let mut said: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for episode in episodes {
        for (written, spoken) in &episode.pronunciations {
            said.entry(written.clone())
                .or_default()
                .entry(spoken.clone())
                .or_default()
                .push(episode.title.clone());
        }
    }
    let mut issues = Vec::new();
    for (written, forms) in said {
        if forms.len() > 1 {
            let mut titles: Vec<String> = Vec::new();
            for owners in forms.values() {
                for title in owners {
                    if !titles.contains(title) {
                        titles.push(title.clone());
                    }
                }
            }
            let uses: Vec<String> = forms
                .iter()
                .map(|(spoken, owners)| format!("\"{spoken}\" in {}", quoted(owners)))
                .collect();
            issues.push(SeriesIssue {
                kind: "pronunciation_conflict".to_owned(),
                episodes: titles,
                message: format!(
                    "\"{written}\" has different pronunciations: {}; use one spoken form in every episode.",
                    uses.join("; ")
                ),
            });
        }
        let lacking: Vec<String> = episodes
            .iter()
            .filter(|episode| !episode.pronunciations.contains_key(&written))
            .filter(|episode| crate::script::spoken_has(&episode.text(), &written))
            .map(|episode| episode.title.clone())
            .collect();
        if !lacking.is_empty() {
            let (spoken, owners) = forms
                .iter()
                .next()
                .expect("every written form has a spoken form");
            let mut titles = lacking.clone();
            for title in owners {
                if !titles.contains(title) {
                    titles.push(title.clone());
                }
            }
            issues.push(SeriesIssue {
                kind: "pronunciation_missing".to_owned(),
                episodes: titles,
                message: format!(
                    "\"{written}\" occurs in {} without a pronunciation, but {} says it \"{spoken}\"; add \
                     \"{written}\": \"{spoken}\" to the pronunciations of {}.",
                    quoted(&lacking),
                    quoted(owners),
                    quoted(&lacking)
                ),
            });
        }
    }
    issues
}

/// Check the scripts of one series together, in order.
pub fn check_series(scripts: &[Value]) -> Result<SeriesReport, PipelineError> {
    let mut episodes = Vec::new();
    for script in scripts {
        episodes.push(load_episode(script)?);
    }
    let mut issues = same_words(&episodes, "opener");
    issues.extend(same_words(&episodes, "closer"));
    issues.extend(pronunciations(&episodes));
    Ok(SeriesReport { issues })
}
