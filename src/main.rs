//! The Vis podcaster worker: tools for scripts, verified renders and audiobooks.

use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use vis_extension::{CallContext, Extension, ExtensionArgs, Result, tool};

use std::path::Path;
use vis_extension::services::{Activity, AttachmentAudience, AttachmentOptions, AttachmentSource};

/// Chat blocks are cut here, so one activity never carries a whole report.
const BLOCK_LIMIT: usize = 4000;

/// Post one activity. A host that refuses it must not fail the tool.
async fn present(cx: &CallContext, headline: &str, summary: &str, content: Vec<Value>) {
    let activity = Activity {
        headline,
        summary,
        content: &content,
        ..Activity::default()
    };
    let _ = cx.activity_publish(activity).await;
}

/// A table block: a header row and the rows under it.
fn table(columns: &[&str], rows: Vec<Vec<String>>) -> Value {
    json!({
        "type": "table",
        "columns": columns,
        "rows": rows.into_iter().take(200).collect::<Vec<Vec<String>>>(),
    })
}

/// A text block, cut to what one activity shows.
fn text_block(text: &str) -> Value {
    let cut: String = text.chars().take(BLOCK_LIMIT).collect();
    json!({"type": "text", "text": cut})
}

/// An audio block that plays an attachment.
fn audio_block(attachment_id: &str, label: &str) -> Value {
    json!({"type": "audio", "attachment_id": attachment_id, "label": label})
}

/// Post the file as a chat attachment for the person, and return its ID.
async fn attach(cx: &CallContext, path: &Path, label: &str) -> Option<String> {
    let options = AttachmentOptions {
        label: Some(label),
        audience: Some(AttachmentAudience::User),
        ..AttachmentOptions::default()
    };
    match cx.attach(AttachmentSource::Path(path), options).await {
        Ok(attachment) => Some(attachment.id),
        Err(_) => None,
    }
}

use vis_podcaster::music;
use vis_podcaster::pipeline::{self, Gates, RenderOptions};
use vis_podcaster::series;
use vis_podcaster::speech::{Engines, HostSpeech, SpeechApi};

const PROMPT: &str = "podcast: write a script, check it with podcast.check(script), then podcast.render(script, out_dir). \
For a series: podcast.check_series(scripts), then podcast.assemble(render_dirs, 'book.m4b'). \
podcast.assemble(..., music='warm') adds an original theme and stings, and speed=1.1 makes the speech 10% faster. \
Read doc('vis-podcaster/podcast') before the first episode.";

/// The session workspace, so a relative path means the same file in every tool.
fn here(_cx: &CallContext) -> std::path::PathBuf {
    std::env::var_os("VIS_WORKSPACE_ROOT")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .canonicalize()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
}

fn path_of(cx: &CallContext, value: &str) -> std::path::PathBuf {
    pipeline::workspace_value(value, &here(cx))
}

fn script_of(cx: &CallContext, value: &Value) -> Value {
    match value {
        Value::String(text) if !text.trim_start().starts_with('{') => {
            Value::String(path_of(cx, text).display().to_string())
        }
        other => other.clone(),
    }
}

fn gates_of(value: Option<Value>) -> Result<Gates> {
    match value {
        None | Some(Value::Null) => Ok(Gates::default()),
        Some(Value::Object(rows)) => serde_json::from_value(Value::Object(rows)).map_err(|error| {
            vis_extension::Error::fault("invalid-arguments", error.to_string(), None)
        }),
        Some(_) => Err(vis_extension::Error::BadArguments),
    }
}

fn failed(error: pipeline::PipelineError) -> vis_extension::Error {
    vis_extension::Error::fault("podcast", error.to_string(), None)
}

#[derive(Deserialize, ExtensionArgs)]
struct Voices {
    /// Limit results to this speech engine.
    engine: Option<String>,
    /// Lower-case language code; null keeps every language.
    language: Option<String>,
}

#[tool(id = "voices", namespace = "podcast", label = "List podcast voices")]
async fn voices(cx: &CallContext, args: Voices) -> Result<Value> {
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let found = pipeline::voices(
        &api,
        &engines,
        args.engine.as_deref(),
        args.language.as_deref(),
    )
    .await
    .map_err(failed)?;
    let rows: Vec<Vec<String>> = found
        .iter()
        .map(|voice| {
            vec![
                voice.engine.clone(),
                voice.id.clone(),
                voice.label.clone(),
                if voice.is_imported {
                    "cloned".to_owned()
                } else {
                    "built-in".to_owned()
                },
            ]
        })
        .collect();
    present(
        cx,
        "List podcast voices",
        &format!("{} voices", found.len()),
        vec![table(&["Engine", "Voice", "Label", "Kind"], rows)],
    )
    .await;
    Ok(serde_json::to_value(found).unwrap_or(Value::Null))
}

#[derive(Deserialize, ExtensionArgs)]
struct AddVoice {
    /// Path or audio bytes from a recording of one speaker.
    recording: String,
    /// Label for the voice.
    name: String,
    /// What the clip says; it improves the clone.
    transcript: Option<String>,
    /// Lower-case language code of the clip.
    language: Option<String>,
}

#[tool(id = "add_voice", namespace = "podcast", label = "Add podcast voice")]
async fn add_voice(cx: &CallContext, args: AddVoice) -> Result<Value> {
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let path = path_of(cx, &args.recording);
    let recording = std::fs::read(&path).map_err(|error| {
        vis_extension::Error::fault(
            "invalid-arguments",
            format!("{}: {error}", path.display()),
            None,
        )
    })?;
    let voice = api
        .add_voice(
            recording,
            args.name,
            engines.cloning,
            args.language,
            args.transcript,
        )
        .await
        .map_err(|error| vis_extension::Error::fault("podcast", error.to_string(), None))?;
    present(
        cx,
        "Add podcast voice",
        &format!("{} ({}:{})", voice.label, voice.engine, voice.id),
        Vec::new(),
    )
    .await;
    Ok(json!({
        "id": voice.id,
        "label": voice.label,
        "engine": voice.engine,
        "language": voice.language,
        "is_imported": voice.is_imported,
    }))
}

#[derive(Deserialize, ExtensionArgs)]
struct UpdateVoice {
    /// The voice to change.
    voice_id: String,
    /// A new label; an empty string removes it.
    name: Option<String>,
    /// A new language; an empty string removes it.
    language: Option<String>,
    /// A new clip transcript; an empty string removes it.
    transcript: Option<String>,
}

#[tool(
    id = "update_voice",
    namespace = "podcast",
    label = "Update podcast voice"
)]
async fn update_voice(cx: &CallContext, args: UpdateVoice) -> Result<Value> {
    if args.name.is_none() && args.language.is_none() && args.transcript.is_none() {
        return Err(vis_extension::Error::fault(
            "invalid-arguments",
            "give name, language or transcript",
            None,
        ));
    }
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let voice = api
        .update_voice(
            args.voice_id,
            engines.cloning,
            args.name,
            args.language,
            args.transcript,
        )
        .await
        .map_err(|error| vis_extension::Error::fault("podcast", error.to_string(), None))?;
    present(
        cx,
        "Update podcast voice",
        &format!("{} ({}:{})", voice.label, voice.engine, voice.id),
        Vec::new(),
    )
    .await;
    Ok(json!({
        "id": voice.id,
        "label": voice.label,
        "engine": voice.engine,
        "language": voice.language,
        "is_imported": voice.is_imported,
    }))
}

#[derive(Deserialize, ExtensionArgs)]
struct RemoveVoice {
    /// The voice to delete.
    voice_id: String,
}

#[tool(
    id = "remove_voice",
    namespace = "podcast",
    label = "Remove podcast voice"
)]
async fn remove_voice(cx: &CallContext, args: RemoveVoice) -> Result<Value> {
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let target = args.voice_id.clone();
    let removed = api
        .remove_voice(args.voice_id, engines.cloning)
        .await
        .map_err(|error| vis_extension::Error::fault("podcast", error.to_string(), None))?;
    present(
        cx,
        "Remove podcast voice",
        &format!(
            "{target}: {}",
            if removed { "removed" } else { "not found" }
        ),
        Vec::new(),
    )
    .await;
    Ok(json!(removed))
}

#[derive(Deserialize, ExtensionArgs)]
struct Check {
    /// Episode object, JSON text, or path to an episode script.
    script: Value,
}

#[tool(id = "check", namespace = "podcast", label = "Check podcast script")]
async fn check(cx: &CallContext, args: Check) -> Result<Value> {
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let report = pipeline::check(&api, &engines, &script_of(cx, &args.script))
        .await
        .map_err(failed)?;
    let errors = report
        .issues
        .iter()
        .filter(|issue| issue.severity == vis_podcaster::script::Severity::Error)
        .count();
    let summary = format!(
        "{}: {} words, {errors} errors, {} warnings",
        if report.is_ready {
            "Ready"
        } else {
            "Not ready"
        },
        report.words,
        report.issues.len().saturating_sub(errors)
    );
    present(
        cx,
        "Check podcast script",
        &summary,
        vec![text_block(&report.to_string())],
    )
    .await;
    Ok(json!({
        "is_ready": report.is_ready,
        "issues": report.issues,
        "words": report.words,
        "minutes": report.minutes,
        "voices": report.voices,
        "report": report.to_string(),
    }))
}

#[derive(Deserialize, ExtensionArgs)]
struct Render {
    /// Episode object, JSON text, or path to an episode script.
    script: Value,
    /// Folder for the episode, its takes and its manifest.
    out_dir: String,
    /// Seeds per line before the best take stays.
    max_takes: Option<usize>,
    /// The word error rate above which a take is spoken again.
    max_wer: Option<f64>,
    /// Override named quality thresholds; null uses the defaults.
    gates: Option<Value>,
    /// Speak again from the cached takes and let the judge hear every part again.
    force: Option<bool>,
}

#[tool(id = "render", namespace = "podcast", label = "Render podcast")]
async fn render(cx: &CallContext, args: Render) -> Result<Value> {
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let out_dir = path_of(cx, &args.out_dir);
    let script = script_of(cx, &args.script);
    let gates = gates_of(args.gates)?;
    let options = RenderOptions {
        max_takes: args.max_takes.unwrap_or(3),
        max_wer: args.max_wer.unwrap_or(0.08),
        gates,
        force: args.force.unwrap_or(false),
        progress: None,
    };
    // The render reports its lines through a channel, so the chat shows progress while it works.
    let (sender, mut updates) = tokio::sync::mpsc::unbounded_channel::<(usize, usize, String)>();
    let mut sender = Some(move |done: usize, total: usize, message: &str| {
        let _ = sender.send((done, total, message.to_owned()));
    });
    let rendering = async {
        let progress = sender
            .as_ref()
            .map(|sender| sender as &dyn Fn(usize, usize, &str));
        let outcome = pipeline::render(
            &api,
            &engines,
            &script,
            &out_dir,
            RenderOptions {
                progress,
                ..options
            },
        )
        .await;
        // Closing the channel ends the publisher, so the two futures finish together.
        drop(sender.take());
        outcome
    };
    let publishing = async {
        while let Some((done, total, message)) = updates.recv().await {
            let content = vec![json!({
                "type": "progress",
                "label": "Lines",
                "value": done,
                "total": total,
            })];
            present(cx, "Render podcast", &message, content).await;
        }
    };
    let (result, ()) = tokio::join!(rendering, publishing);
    let result = result.map_err(failed)?;
    let episode = attach(cx, &result.audio, "Episode").await;
    let review = match &result.review {
        Some(path) => attach(cx, path, "Changes").await,
        None => None,
    };
    let quality = &result.quality;
    let verdict = if quality.failures.is_empty() {
        "passed".to_owned()
    } else {
        format!("{} gate(s) failed", quality.failures.len())
    };
    let state = if result.is_skipped {
        "unchanged, ".to_owned()
    } else if result.changed.is_empty() {
        String::new()
    } else {
        format!("{} changed, ", result.changed.len())
    };
    let mut content = Vec::new();
    if let Some(id) = &episode {
        content.push(audio_block(id, "Episode"));
    }
    if let Some(id) = &review {
        content.push(audio_block(id, "Changes"));
    }
    content.push(text_block(&result.to_string()));
    present(
        cx,
        "Render podcast",
        &format!(
            "{state}{:.1} min, {} lines, WER {:.1}%, {verdict}",
            quality.seconds / 60.0,
            result.takes.len(),
            quality.wer * 100.0
        ),
        content,
    )
    .await;
    let review_path = result
        .review
        .as_ref()
        .map(|path| path.display().to_string());
    Ok(json!({
        "audio": result.audio.display().to_string(),
        "transcript": result.transcript.display().to_string(),
        "manifest": result.manifest.display().to_string(),
        "takes": result.takes,
        "retakes": result.retakes,
        "unverified": result.unverified,
        "render_seconds": result.render_seconds,
        "quality": result.quality,
        "changed": result.changed,
        "review": review_path,
        "attachment_id": episode,
        "review_attachment_id": review,
        "is_skipped": result.is_skipped,
        "report": result.to_string(),
    }))
}

#[derive(Deserialize, ExtensionArgs)]
struct Evaluate {
    /// Path to the audio to measure.
    audio_file: String,
    /// Episode object, JSON text, path to an episode script, or the plain reference text.
    script: Value,
    /// Override named quality thresholds; null uses the defaults.
    gates: Option<Value>,
    /// Time limit in seconds.
    timeout: Option<f64>,
}

#[tool(id = "evaluate", namespace = "podcast", label = "Evaluate podcast")]
async fn evaluate(cx: &CallContext, args: Evaluate) -> Result<Value> {
    let api = HostSpeech::new(cx);
    let engines = Engines::default();
    let audio_file = path_of(cx, &args.audio_file);
    let script = script_of(cx, &args.script);
    let quality = pipeline::evaluate(
        &api,
        &engines,
        &audio_file,
        &script,
        gates_of(args.gates)?,
        Duration::from_secs_f64(args.timeout.unwrap_or(3600.0)),
    )
    .await
    .map_err(failed)?;
    let verdict = if quality.failures.is_empty() {
        "passed".to_owned()
    } else {
        format!("{} gate(s) failed", quality.failures.len())
    };
    present(
        cx,
        "Evaluate podcast",
        &format!("WER {:.1}%, {verdict}", quality.wer * 100.0),
        vec![text_block(&quality.to_string())],
    )
    .await;
    Ok(serde_json::to_value(&quality).unwrap_or(Value::Null))
}

#[derive(Deserialize, ExtensionArgs)]
struct CheckSeries {
    /// Episode objects, JSON text or script paths in series order.
    scripts: Vec<Value>,
}

#[tool(
    id = "check_series",
    namespace = "podcast",
    label = "Check podcast series"
)]
async fn check_series(cx: &CallContext, args: CheckSeries) -> Result<Value> {
    let scripts: Vec<Value> = args
        .scripts
        .iter()
        .map(|script| script_of(cx, script))
        .collect();
    let report = series::check_series(&scripts).map_err(failed)?;
    let verdict = if report.is_passed() {
        "passed".to_owned()
    } else {
        format!("{} issue(s)", report.issues.len())
    };
    present(
        cx,
        "Check podcast series",
        &verdict,
        vec![text_block(&report.to_string())],
    )
    .await;
    Ok(json!({
        "issues": report.issues.iter().map(|issue| json!({
            "kind": issue.kind,
            "episodes": issue.episodes,
            "message": issue.message,
        })).collect::<Vec<Value>>(),
        "is_passed": report.is_passed(),
        "report": report.to_string(),
    }))
}

#[derive(Deserialize, ExtensionArgs)]
struct Assemble {
    /// Render folders or manifest paths in chapter order.
    renders: Vec<String>,
    /// Path to the MP3, M4B or M4A book.
    out_file: String,
    /// Seconds of silence between chapters.
    gap: Option<f64>,
    /// Target chapter loudness in LUFS.
    lufs: Option<f64>,
    /// Book title. Null uses the show name from the first render.
    title: Option<String>,
    /// Book artist. Null omits it.
    artist: Option<String>,
    /// One custom title per chapter.
    titles: Option<Vec<String>>,
    /// A mood, a theme file, or a map with theme and sting files and levels.
    music: Option<Value>,
    /// Playback tempo multiplier for speech.
    speed: Option<f64>,
    /// Time limit in seconds.
    timeout: Option<f64>,
}

#[tool(id = "assemble", namespace = "podcast", label = "Assemble audiobook")]
async fn assemble(cx: &CallContext, args: Assemble) -> Result<Value> {
    let renders: Vec<std::path::PathBuf> =
        args.renders.iter().map(|path| path_of(cx, path)).collect();
    let out_file = path_of(cx, &args.out_file);
    let workspace = here(cx);
    let music = match &args.music {
        Some(Value::String(text)) if music::MOODS.contains(&text.as_str()) => args.music.clone(),
        Some(value) => Some(match value {
            Value::String(text) => Value::String(path_of(cx, text).display().to_string()),
            Value::Object(rows) => {
                let mut rows = rows.clone();
                for key in ["theme", "sting"] {
                    if let Some(Value::String(text)) = rows.get(key) {
                        let path = pipeline::workspace_value(text, &workspace);
                        rows.insert(key.to_owned(), Value::String(path.display().to_string()));
                    }
                }
                Value::Object(rows)
            }
            other => other.clone(),
        }),
        None => None,
    };
    let options = series::Assemble {
        gap: args.gap.unwrap_or(1.6),
        lufs: args.lufs.unwrap_or(-16.0),
        title: args.title,
        artist: args.artist,
        titles: args.titles,
        music,
        speed: args.speed.unwrap_or(1.0),
        timeout: args.timeout.map_or(1800, |seconds| seconds as u64),
    };
    let book = series::assemble(&renders, &out_file, &options).map_err(failed)?;
    let rows: Vec<Vec<String>> = book
        .chapters
        .iter()
        .map(|chapter| {
            vec![
                chapter.title.clone(),
                format!("{:.1}", chapter.start / 60.0),
                format!("{:.1}", (chapter.end - chapter.start) / 60.0),
            ]
        })
        .collect();
    present(
        cx,
        "Assemble audiobook",
        &book.to_string(),
        vec![table(&["Chapter", "Start (min)", "Length (min)"], rows)],
    )
    .await;
    Ok(json!({
        "audio": book.audio.display().to_string(),
        "transcript": book.transcript.display().to_string(),
        "chapters": book.chapters.iter().map(|chapter| json!({
            "title": chapter.title,
            "start": chapter.start,
            "end": chapter.end,
            "source": chapter.source.display().to_string(),
        })).collect::<Vec<Value>>(),
        "seconds": book.seconds,
        "loudness": {
            "lufs": book.loudness.lufs,
            "true_peak": book.loudness.true_peak,
            "lra": book.loudness.lra,
        },
        "report": book.to_string(),
    }))
}

fn main() -> Result<()> {
    let extension = Extension::new()
        .prompt(PROMPT)
        .tool(voices)
        .tool(add_voice)
        .tool(update_voice)
        .tool(remove_voice)
        .tool(check)
        .tool(render)
        .tool(evaluate)
        .tool(check_series)
        .tool(assemble);
    #[cfg(feature = "manifest")]
    if vis_extension::manifest::command(
        &extension,
        json!({
            "contract_version": 2,
            "name": "vis-podcaster",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Produce two-host podcasts with Vis speech engines, ASR-verified takes and quality gates.",
            "category": "workflows",
            "alias": "podcast",
            "settings": [],
            "permissions": {
                "files": [{
                    "path": "${workspace}",
                    "mode": "read_write",
                    "reason": "Read the script and write the episode, its takes, its manifest and its changes."
                }],
                "env": ["VIS_PODCASTER_TTS_ENGINE", "VIS_PODCASTER_CLONING_ENGINE", "VIS_PODCASTER_ASR_ENGINE", "VIS_PODCASTER_JUDGE_ENGINE"],
                "executables": {
                    "ffmpeg": {"reason": "Decode, master and encode the episode audio."}
                }
            },
            "skills": [{"path": "skills/podcast", "settings": false}],
            "implementations": {"native": {
                "entry": format!("bin/vis-podcaster{}", std::env::consts::EXE_SUFFIX),
                "protocol": {"min": 1, "max": 1}
            }},
        }),
        "vis-extension.json",
    )? {
        return Ok(());
    }
    vis_extension::serve(extension)
}
