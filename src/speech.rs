//! The speech engines that the podcast uses, and the host client behind them.
//!
//! Every engine is named by a config value, so a new engine needs no code change.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use vis_extension::CallContext;
use vis_extension::services::{AddVoice, Speak, Transcribe, UpdateVoice};
pub use vis_extension::services::{SpeechSpan, Transcription};

/// The text-to-speech engine of a host that names no engine.
pub const TTS_ENGINE: &str = "supertonic-local";
/// The engine that clones a voice from a recording. Cloned voices speak in this engine.
pub const CLONING_ENGINE: &str = "zonos3-local";
/// The recognizer that checks each take.
pub const ASR_ENGINE: &str = "gigaam-local";

/// How long one speech call may take, in seconds.
pub const SPEAK_TIMEOUT: u64 = 600;
/// How long one transcription may take, in seconds.
pub const TRANSCRIBE_TIMEOUT: u64 = 600;

/// A speech call failed. The message names the engine, so a person can fix the setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechError(pub String);

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for SpeechError {}

impl From<String> for SpeechError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

/// The result of one speech call. The future borrows the call context.
pub type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, SpeechError>> + 'a>>;

/// A voice of one engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    pub id: String,
    pub label: String,
    pub engine: String,
    pub language: Option<String>,
    pub is_imported: bool,
}

/// Synthesized audio, as the engine wrote it: WAV for the local engines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audio {
    pub bytes: Vec<u8>,
}

/// The speech interface that the podcast pipeline uses.
pub trait SpeechApi {
    /// The voices of one engine, or of the selected engine.
    fn voices(&self, engine: Option<String>) -> Answer<'_, Vec<Voice>>;
    /// Speak `text` in `voice`.
    fn speak(
        &self,
        text: String,
        engine: String,
        voice: String,
        seed: u32,
        language: Option<String>,
    ) -> Answer<'_, Audio>;
    /// Transcribe a WAV file.
    fn transcribe(
        &self,
        wav: Vec<u8>,
        engine: Option<String>,
        timeout: Duration,
    ) -> Answer<'_, Transcription>;
    /// Clone a voice from a recording.
    fn add_voice(
        &self,
        recording: Vec<u8>,
        name: String,
        engine: String,
        language: Option<String>,
        transcript: Option<String>,
    ) -> Answer<'_, Voice>;
    /// Change a cloned voice.
    fn update_voice(
        &self,
        voice_id: String,
        engine: String,
        name: Option<String>,
        language: Option<String>,
        transcript: Option<String>,
    ) -> Answer<'_, Voice>;
    /// Delete a cloned voice. False means that the engine had no such voice.
    fn remove_voice(&self, voice_id: String, engine: String) -> Answer<'_, bool>;
}

/// The engine names that one episode uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engines {
    /// The engine of a host that names none.
    pub tts: String,
    /// The engine that keeps cloned voices.
    pub cloning: String,
    /// The recognizer that checks each take.
    pub asr: String,
    /// The recognizer that judges the mix; it differs from `asr` when a second engine is installed.
    pub judge: String,
}

impl Default for Engines {
    fn default() -> Self {
        Self {
            tts: setting("VIS_PODCASTER_TTS_ENGINE").unwrap_or_else(|| TTS_ENGINE.to_owned()),
            cloning: setting("VIS_PODCASTER_CLONING_ENGINE")
                .unwrap_or_else(|| CLONING_ENGINE.to_owned()),
            asr: setting("VIS_PODCASTER_ASR_ENGINE").unwrap_or_else(|| ASR_ENGINE.to_owned()),
            judge: setting("VIS_PODCASTER_JUDGE_ENGINE").unwrap_or_else(|| ASR_ENGINE.to_owned()),
        }
    }
}

fn setting(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The host speech service of the calling session.
pub struct HostSpeech<'a> {
    cx: &'a CallContext,
}

impl<'a> HostSpeech<'a> {
    /// The speech service of a tool call.
    #[must_use]
    pub fn new(cx: &'a CallContext) -> Self {
        Self { cx }
    }
}

fn fail(error: vis_extension::Error) -> SpeechError {
    SpeechError(error.to_string())
}

impl SpeechApi for HostSpeech<'_> {
    fn voices(&self, engine: Option<String>) -> Answer<'_, Vec<Voice>> {
        let cx = self.cx;
        Box::pin(async move {
            let name = engine.clone();
            let found = cx.speech().voices(engine.as_deref()).await.map_err(fail)?;
            Ok(found
                .into_iter()
                .map(|voice| Voice {
                    label: voice.name().to_owned(),
                    id: voice.id,
                    engine: name.clone().unwrap_or_default(),
                    language: voice.language,
                    is_imported: voice.is_imported,
                })
                .collect())
        })
    }

    fn speak(
        &self,
        text: String,
        engine: String,
        voice: String,
        seed: u32,
        language: Option<String>,
    ) -> Answer<'_, Audio> {
        let cx = self.cx;
        Box::pin(async move {
            let mut request = Speak::new(text)
                .engine(engine)
                .voice(voice)
                .seed(seed)
                .timeout(Duration::from_secs(SPEAK_TIMEOUT));
            if let Some(language) = language {
                request = request.language(language);
            }
            let audio = cx.speech().speak(request).await.map_err(fail)?;
            Ok(Audio { bytes: audio.bytes })
        })
    }

    fn transcribe(
        &self,
        wav: Vec<u8>,
        engine: Option<String>,
        timeout: Duration,
    ) -> Answer<'_, Transcription> {
        let cx = self.cx;
        Box::pin(async move {
            let mut request = Transcribe::new(wav).preserve_audio().timeout(timeout);
            if let Some(engine) = engine {
                request = request.engine(engine);
            }
            cx.speech().transcribe(request).await.map_err(fail)
        })
    }

    fn add_voice(
        &self,
        recording: Vec<u8>,
        name: String,
        engine: String,
        language: Option<String>,
        transcript: Option<String>,
    ) -> Answer<'_, Voice> {
        let cx = self.cx;
        Box::pin(async move {
            let mut request = AddVoice::new(recording, name)
                .engine(engine.clone())
                .timeout(Duration::from_secs(SPEAK_TIMEOUT));
            if let Some(language) = language {
                request = request.language(language);
            }
            if let Some(transcript) = transcript {
                request = request.transcript(transcript);
            }
            let voice = cx.speech().add_voice(request).await.map_err(fail)?;
            Ok(Voice {
                label: voice.name().to_owned(),
                id: voice.id,
                engine,
                language: voice.language,
                is_imported: true,
            })
        })
    }

    fn update_voice(
        &self,
        voice_id: String,
        engine: String,
        name: Option<String>,
        language: Option<String>,
        transcript: Option<String>,
    ) -> Answer<'_, Voice> {
        let cx = self.cx;
        Box::pin(async move {
            let mut request = UpdateVoice::new(voice_id.clone()).engine(engine.clone());
            if let Some(name) = name {
                request = request.name(name);
            }
            if let Some(language) = language {
                request = request.language(language);
            }
            if let Some(transcript) = transcript {
                request = request.transcript(transcript);
            }
            let voice = cx.speech().update_voice(request).await.map_err(fail)?;
            Ok(Voice {
                label: voice.name().to_owned(),
                id: voice.id,
                engine,
                language: voice.language,
                is_imported: true,
            })
        })
    }

    fn remove_voice(&self, voice_id: String, engine: String) -> Answer<'_, bool> {
        let cx = self.cx;
        Box::pin(async move {
            cx.speech()
                .remove_voice(&voice_id, Some(&engine))
                .await
                .map_err(fail)
        })
    }
}
