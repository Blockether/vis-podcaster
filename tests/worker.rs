//! One episode end to end: script in, verified takes, a mastered mix and its subtitles out.
//!
//! The speech engines are scripted, so the test needs no model and no gateway.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use vis_podcaster::audio::{Clip, RATE, encode_wav};
use vis_podcaster::pipeline::{Gates, RenderOptions, render};
use vis_podcaster::speech::{
    Answer, Audio, Engines, SpeechApi, SpeechError, SpeechSpan, Transcription, Voice,
};
use vis_podcaster::text::word_count;

/// A speech engine that answers with a tone and remembers what it was asked to say.
#[derive(Default)]
struct Fake {
    /// The texts that the pipeline asked for, oldest first.
    spoken: RefCell<VecDeque<String>>,
    /// Everything that was spoken, in order.
    all: RefCell<Vec<String>>,
}

fn tone(seconds: f64) -> Clip {
    let total = (seconds * f64::from(RATE)) as usize;
    let samples: Vec<i16> = (0..total)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            ((2.0 * std::f64::consts::PI * 220.0 * t).sin() * 0.2 * 32_767.0) as i16
        })
        .collect();
    Clip {
        rate: RATE,
        samples,
    }
}

impl SpeechApi for Fake {
    fn voices(&self, engine: Option<String>) -> Answer<'_, Vec<Voice>> {
        Box::pin(async move {
            if engine
                .as_deref()
                .is_some_and(|engine| engine != "supertonic-local")
            {
                return Err(SpeechError::from(format!(
                    "no engine {}",
                    engine.unwrap_or_default()
                )));
            }
            Ok(["M1", "M2"]
                .into_iter()
                .map(|id| Voice {
                    id: id.to_owned(),
                    label: id.to_owned(),
                    engine: "supertonic-local".to_owned(),
                    language: Some("en".to_owned()),
                    is_imported: false,
                })
                .collect())
        })
    }

    fn speak(
        &self,
        text: String,
        _engine: String,
        _voice: String,
        _seed: u32,
        _language: Option<String>,
    ) -> Answer<'_, Audio> {
        Box::pin(async move {
            // One word at 0.4 s is 150 words per minute, inside the gates of the test below.
            let seconds = word_count(&text) as f64 * 0.4;
            self.spoken.borrow_mut().push_back(text.clone());
            self.all.borrow_mut().push(text);
            Ok(Audio {
                bytes: encode_wav(&tone(seconds)),
            })
        })
    }

    fn transcribe(
        &self,
        wav: Vec<u8>,
        _engine: Option<String>,
        _timeout: Duration,
    ) -> Answer<'_, Transcription> {
        Box::pin(async move {
            if wav.is_empty() {
                return Err(SpeechError::from("empty recording".to_owned()));
            }
            // A take is checked right after it is spoken; the mix is judged once the takes are done.
            let heard = self
                .spoken
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| self.all.borrow().join(" "));
            Ok(Transcription {
                text: heard,
                speech_spans: vec![SpeechSpan {
                    start_ms: 300,
                    end_ms: 600,
                }],
            })
        })
    }

    fn add_voice(
        &self,
        _recording: Vec<u8>,
        name: String,
        engine: String,
        _language: Option<String>,
        _transcript: Option<String>,
    ) -> Answer<'_, Voice> {
        Box::pin(async move {
            Ok(Voice {
                id: name.to_lowercase(),
                label: name,
                engine,
                language: None,
                is_imported: true,
            })
        })
    }

    fn update_voice(
        &self,
        voice_id: String,
        engine: String,
        name: Option<String>,
        _language: Option<String>,
        _transcript: Option<String>,
    ) -> Answer<'_, Voice> {
        Box::pin(async move {
            Ok(Voice {
                id: voice_id,
                label: name.unwrap_or_default(),
                engine,
                language: None,
                is_imported: true,
            })
        })
    }

    fn remove_voice(&self, _voice_id: String, _engine: String) -> Answer<'_, bool> {
        Box::pin(async { Ok(true) })
    }
}

fn script() -> serde_json::Value {
    json!({
        "title": "The Salt Road",
        "show": "Long Roads",
        "language": "en",
        "hosts": [{"id": "ann", "name": "Ann", "voice": "M1"}],
        "lines": [{"speaker": "ann", "text": "Salt moved kingdoms before gold did."}],
        "critical_facts": ["salt moved kingdoms"],
        "sources": ["Unesco trade routes"]
    })
}

fn work_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vis-podcaster-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

fn loose_gates() -> Gates {
    // The tone is not speech, so the loudness and pace gates of a real episode cannot hold.
    Gates {
        max_wer: 0.5,
        min_fact_recall: 0.0,
        lufs_tolerance: 20.0,
        max_true_peak: 0.0,
        min_wpm: 30.0,
        max_wpm: 600.0,
        max_pause: 5.0,
        ..Gates::default()
    }
}

fn options() -> RenderOptions<'static> {
    RenderOptions {
        max_takes: 1,
        max_wer: 0.5,
        gates: loose_gates(),
        force: true,
        progress: None,
    }
}

fn has(path: &Path) -> bool {
    path.is_file() && std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0)
}

#[tokio::test]
async fn one_episode_renders_with_a_verified_take() {
    let out = work_dir("e2e");
    let api = Fake::default();
    let engines = Engines::default();
    let rendered = render(&api, &engines, &script(), &out, options())
        .await
        .expect("the episode renders");
    assert_eq!(rendered.takes.len(), 1);
    assert_eq!(rendered.retakes, 0);
    assert!(rendered.takes[0].is_verified);
    assert!(rendered.takes[0].wer < 0.01, "{}", rendered.takes[0].wer);
    assert_eq!(
        rendered.takes[0].heard,
        "Salt moved kingdoms before gold did."
    );
    assert!(has(&rendered.audio), "{:?}", rendered.audio);
    assert!(has(&rendered.transcript), "{:?}", rendered.transcript);
    assert!(has(&rendered.manifest), "{:?}", rendered.manifest);
    assert!(has(&out.join("episode.vtt")), "the subtitles");
    assert!(
        rendered.quality.failures.is_empty(),
        "{:?}",
        rendered.quality.failures
    );
    assert_eq!(rendered.quality.facts_heard, 1);
    let _ = std::fs::remove_dir_all(&out);
}

#[tokio::test]
async fn a_host_without_a_voice_stops_the_render() {
    let out = work_dir("novoice");
    let api = Fake::default();
    let mut data = script();
    data["hosts"][0]["voice"] = json!("M9");
    let error = render(&api, &Engines::default(), &data, &out, options())
        .await
        .expect_err("M9 does not exist");
    assert!(error.to_string().contains("is not available"), "{error}");
    let _ = std::fs::remove_dir_all(&out);
}

#[tokio::test]
async fn the_second_render_reuses_the_takes() {
    let out = work_dir("cache");
    let api = Fake::default();
    let engines = Engines::default();
    render(&api, &engines, &script(), &out, options())
        .await
        .expect("first render");
    let again = render(
        &api,
        &engines,
        &script(),
        &out,
        RenderOptions {
            force: false,
            ..options()
        },
    )
    .await
    .expect("second render");
    assert!(again.takes[0].is_cached);
    assert_eq!(again.retakes, 0);
    assert!(again.is_skipped);
    // Rebuild the subtitles without redoing the judge call.
    std::fs::remove_file(&again.transcript).unwrap();
    let rebuilt = render(
        &api,
        &engines,
        &script(),
        &out,
        RenderOptions {
            force: false,
            ..options()
        },
    )
    .await
    .unwrap();
    assert!(rebuilt.quality.parts[0].is_cached);
    assert_eq!(rebuilt.quality.speech_spans, again.quality.speech_spans);
    let first = (again.takes[0].start * 1000.).round() as u64;
    assert_eq!(
        again.quality.speech_spans[0],
        SpeechSpan {
            start_ms: first + 100,
            end_ms: first + 400
        }
    );
    let _ = std::fs::remove_dir_all(&out);
}
