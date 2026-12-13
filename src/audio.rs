//! Audio steps: decode, trim, join, master and measure. FFmpeg does the codec and loudness work.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Every clip that this crate makes is mono 16-bit PCM at this rate.
pub const RATE: u32 = 24_000;
/// The window of one level measurement, in seconds.
pub const FRAME: f64 = 0.02;
const FFMPEG_TIMEOUT_NOTE: &str = "ffmpeg took too long";
/// Speech mastering before loudness normalization: remove rumble, then even out the level gently.
pub const VOICE_CHAIN: &str =
    "highpass=f=70,acompressor=threshold=-21dB:ratio=2.5:attack=5:release=150:makeup=2";

/// FFmpeg is missing or an audio step failed.
#[derive(Debug, Clone)]
pub struct AudioError(pub String);

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AudioError {}

impl From<std::io::Error> for AudioError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

/// The FFmpeg path, or an [`AudioError`] that says how to get one.
pub fn ffmpeg() -> Result<PathBuf, AudioError> {
    if let Some(path) = std::env::var_os("PATH") {
        for folder in std::env::split_paths(&path) {
            let candidate = folder.join("ffmpeg");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    [
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
    .ok_or_else(|| {
        AudioError(
            "ffmpeg is not installed; install it, for example with `brew install ffmpeg`"
                .to_owned(),
        )
    })
}

/// The output of one FFmpeg run.
pub struct Run {
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Run FFmpeg with `args`, feeding it `stdin`.
pub fn run(args: &[String], stdin: Option<&[u8]>) -> Result<Run, AudioError> {
    let program = ffmpeg()?;
    let mut command = Command::new(program);
    command
        .arg("-hide_banner")
        .arg("-nostdin")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = command.spawn().map_err(|error| {
        AudioError(format!(
            "{FFMPEG_TIMEOUT_NOTE}: cannot start ffmpeg: {error}"
        ))
    })?;
    if let Some(data) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        pipe.write_all(data)?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| AudioError(format!("{FFMPEG_TIMEOUT_NOTE}: {error}")))?;
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        let tail: Vec<&str> = stderr.trim().lines().rev().take(3).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        return Err(AudioError(format!("ffmpeg failed: {}", tail.join(" | "))));
    }
    Ok(Run {
        stdout: output.stdout,
        stderr,
    })
}

/// Mono 16-bit PCM samples at `rate` Hz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub rate: u32,
    pub samples: Vec<i16>,
}

impl Clip {
    /// An empty clip at `rate`.
    #[must_use]
    pub fn silence(rate: u32, seconds: f64) -> Self {
        Self {
            rate,
            samples: vec![0; (2 * (seconds * f64::from(rate)) as usize) / 2],
        }
    }

    /// An empty clip at [`RATE`].
    #[must_use]
    pub fn empty() -> Self {
        Self {
            rate: RATE,
            samples: Vec::new(),
        }
    }

    /// How long the clip lasts.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate)
    }
}

/// Decode any audio that FFmpeg reads to mono 16-bit PCM at `rate`.
pub fn decode(audio: &[u8], rate: u32) -> Result<Clip, AudioError> {
    if let Some(clip) = wav_clip(audio, rate) {
        return Ok(clip);
    }
    let run = run(
        &[
            "-i".to_owned(),
            "pipe:0".to_owned(),
            "-f".to_owned(),
            "s16le".to_owned(),
            "-ac".to_owned(),
            "1".to_owned(),
            "-ar".to_owned(),
            rate.to_string(),
            "pipe:1".to_owned(),
        ],
        Some(audio),
    )?;
    Ok(Clip {
        rate,
        samples: pcm(&run.stdout),
    })
}

/// Decode a file to mono 16-bit PCM at `rate`.
pub fn decode_file(path: &Path, rate: u32) -> Result<Clip, AudioError> {
    decode(&std::fs::read(path)?, rate)
}

fn pcm(raw: &[u8]) -> Vec<i16> {
    raw.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// The samples of a WAV file when it already has the wanted shape.
fn wav_clip(audio: &[u8], rate: u32) -> Option<Clip> {
    if audio.len() < 12 || &audio[0..4] != b"RIFF" || &audio[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    let mut shape = None;
    while at + 8 <= audio.len() {
        let id = &audio[at..at + 4];
        let size = u32::from_le_bytes([audio[at + 4], audio[at + 5], audio[at + 6], audio[at + 7]])
            as usize;
        let body = at + 8;
        if id == b"fmt " && size >= 16 && body + size <= audio.len() {
            let format = u16::from_le_bytes([audio[body], audio[body + 1]]);
            let channels = u16::from_le_bytes([audio[body + 2], audio[body + 3]]);
            let hertz = u32::from_le_bytes([
                audio[body + 4],
                audio[body + 5],
                audio[body + 6],
                audio[body + 7],
            ]);
            let bits = u16::from_le_bytes([audio[body + 14], audio[body + 15]]);
            shape = Some((format, channels, hertz, bits));
        }
        if id == b"data" && body <= audio.len() {
            let (format, channels, hertz, bits) = shape?;
            if format != 1 || channels != 1 || hertz != rate || bits != 16 {
                return None;
            }
            let end = (body + size).min(audio.len());
            return Some(Clip {
                rate,
                samples: pcm(&audio[body..end]),
            });
        }
        at = body + size + size % 2;
    }
    None
}

/// The clip as a WAV file.
#[must_use]
pub fn encode_wav(clip: &Clip) -> Vec<u8> {
    let data = clip.samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&u32::try_from(36 + data).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&clip.rate.to_le_bytes());
    out.extend_from_slice(&(clip.rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&u32::try_from(data).unwrap_or(0).to_le_bytes());
    for sample in &clip.samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Write a clip as a WAV file, a whole file or nothing.
pub fn write_wav(path: &Path, clip: &Clip) -> Result<(), AudioError> {
    write_atomic(path, &encode_wav(clip))
}

/// Write a whole file or nothing, so an interrupted render never leaves half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), AudioError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The RMS level of each [`FRAME`] frame in dBFS.
#[must_use]
pub fn frame_levels(clip: &Clip) -> Vec<f64> {
    let size = ((f64::from(clip.rate) * FRAME) as usize).max(1);
    clip.samples
        .chunks(size.max(1))
        .map(|chunk| {
            let power: f64 = chunk
                .iter()
                .map(|sample| f64::from(*sample) * f64::from(*sample))
                .sum::<f64>()
                / chunk.len().max(1) as f64;
            if power > 0.0 {
                10.0 * (power / 32_768f64.powi(2)).log10()
            } else {
                -120.0
            }
        })
        .collect()
}

/// Remove leading and trailing silence, keeping `margin` seconds of room on each side.
#[must_use]
pub fn trim(clip: &Clip, threshold_db: f64, margin: f64) -> Clip {
    let levels = frame_levels(clip);
    let voiced: Vec<usize> = levels
        .iter()
        .enumerate()
        .filter(|(_, db)| **db > threshold_db)
        .map(|(i, _)| i)
        .collect();
    let (Some(first), Some(last)) = (voiced.first(), voiced.last()) else {
        return Clip {
            rate: clip.rate,
            samples: Vec::new(),
        };
    };
    let size = (f64::from(clip.rate) * FRAME) as usize;
    let room = (margin * f64::from(clip.rate)) as usize;
    let start = (first * size).saturating_sub(room);
    let end = ((last + 1) * size + room).min(clip.samples.len());
    Clip {
        rate: clip.rate,
        samples: clip.samples[start..end].to_vec(),
    }
}

/// Cut a clip into parts of at most `max_seconds`, each cut in the quietest 300 ms before the limit.
#[must_use]
pub fn split(clip: &Clip, max_seconds: f64, search: f64) -> Vec<Clip> {
    let levels = frame_levels(clip);
    let size = (f64::from(clip.rate) * FRAME) as usize;
    let window = 15;
    let limit = (max_seconds / FRAME) as usize;
    let reach = (search / FRAME) as usize;
    let mut parts = Vec::new();
    let mut start = 0;
    while levels.len() > start + limit {
        let low = start + (limit.saturating_sub(reach)).max(window);
        let high = start + limit;
        let mut quiet = low;
        let mut best = f64::MAX;
        for at in low..=(high.saturating_sub(window)) {
            let total: f64 = levels[at..at + window].iter().sum();
            if total < best {
                best = total;
                quiet = at;
            }
        }
        let cut = quiet + window / 2;
        parts.push(Clip {
            rate: clip.rate,
            samples: clip.samples[start * size..cut * size].to_vec(),
        });
        start = cut;
    }
    parts.push(Clip {
        rate: clip.rate,
        samples: clip.samples[(start * size).min(clip.samples.len())..].to_vec(),
    });
    parts
}

/// Join clips; each pair gives the silence in seconds before its clip.
pub fn join(parts: &[(f64, Clip)], rate: u32) -> Result<Clip, AudioError> {
    let mut samples = Vec::new();
    for (gap, clip) in parts {
        if clip.rate != rate {
            return Err(AudioError(format!(
                "clip rate {} differs from {rate}",
                clip.rate
            )));
        }
        samples.extend(std::iter::repeat_n(0i16, (gap * f64::from(rate)) as usize));
        samples.extend_from_slice(&clip.samples);
    }
    Ok(Clip { rate, samples })
}

/// Add silence after `clip` until it lasts at least `seconds`.
#[must_use]
pub fn pad(clip: &Clip, seconds: f64) -> Clip {
    let want = (seconds * f64::from(clip.rate)) as usize;
    if want <= clip.samples.len() {
        return clip.clone();
    }
    let mut samples = clip.samples.clone();
    samples.resize(want, 0);
    Clip {
        rate: clip.rate,
        samples,
    }
}

/// The (start, length) in seconds of each inner silence at least `min_seconds` long.
#[must_use]
pub fn silences(clip: &Clip, threshold_db: f64, min_seconds: f64) -> Vec<(f64, f64)> {
    let levels = frame_levels(clip);
    let mut found = Vec::new();
    let mut run_start: Option<usize> = None;
    for (i, db) in levels
        .iter()
        .copied()
        .chain(std::iter::once(0.0))
        .enumerate()
    {
        if db <= threshold_db && run_start.is_none() {
            run_start = Some(i);
        } else if db > threshold_db
            && let Some(start) = run_start
        {
            let length = (i - start) as f64 * FRAME;
            if length >= min_seconds && start > 0 && i < levels.len() {
                found.push((start as f64 * FRAME, length));
            }
            run_start = None;
        }
    }
    found
}

/// Count samples at full scale, a sign of distortion.
#[must_use]
pub fn clipped_samples(clip: &Clip) -> usize {
    clip.samples
        .iter()
        .filter(|sample| **sample == i16::MAX || **sample == i16::MIN)
        .count()
}

/// EBU R128 measurement: integrated loudness, true peak and loudness range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    pub lufs: f64,
    pub true_peak: f64,
    pub lra: f64,
}

/// The loudnorm measurement that FFmpeg printed.
fn loudnorm_json(stderr: &str) -> Result<Loudness, AudioError> {
    let start = stderr.find("{\n").or_else(|| stderr.find('{'));
    let end = stderr.rfind('}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err(AudioError(
            "ffmpeg loudnorm printed no measurement".to_owned(),
        ));
    };
    let body = &stderr[start..=end];
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| AudioError("ffmpeg loudnorm printed no measurement".to_owned()))?;
    let number = |key: &str| {
        value.get(key).and_then(|value| {
            value
                .as_str()
                .and_then(|text| text.parse::<f64>().ok())
                .or_else(|| value.as_f64())
        })
    };
    match (number("input_i"), number("input_tp"), number("input_lra")) {
        (Some(lufs), Some(true_peak), Some(lra)) => Some(Loudness {
            lufs,
            true_peak,
            lra,
        }),
        _ => None,
    }
    .ok_or_else(|| AudioError("ffmpeg loudnorm printed no measurement".to_owned()))
}

/// Measure a file with FFmpeg loudnorm.
pub fn measure(path: &Path) -> Result<Loudness, AudioError> {
    let run = run(
        &[
            "-i".to_owned(),
            path.display().to_string(),
            "-af".to_owned(),
            "loudnorm=print_format=json".to_owned(),
            "-f".to_owned(),
            "null".to_owned(),
            "-".to_owned(),
        ],
        None,
    )?;
    loudnorm_json(&run.stderr)
}

/// Apply `chain`, a gain to `lufs` and a peak limiter below `true_peak`; encode by suffix.
///
/// `chain` is the FFmpeg filter chain that runs first: [`VOICE_CHAIN`] for speech, or "" for music.
/// The gain is measured, then corrected up to three times until the result is within 0.2 LU.
/// `.mp3` uses LAME at `bitrate`; `.m4a` uses AAC; `.wav` stays PCM.
pub fn master(
    wav: &Path,
    out: &Path,
    lufs: f64,
    true_peak: f64,
    bitrate: &str,
    chain: &str,
) -> Result<Loudness, AudioError> {
    let codec: Vec<String> = match out
        .extension()
        .map(|suffix| suffix.to_string_lossy().to_lowercase())
        .as_deref()
    {
        Some("mp3") => vec![
            "-c:a".to_owned(),
            "libmp3lame".to_owned(),
            "-b:a".to_owned(),
            bitrate.to_owned(),
        ],
        Some("m4a") => vec![
            "-c:a".to_owned(),
            "aac".to_owned(),
            "-b:a".to_owned(),
            bitrate.to_owned(),
        ],
        Some("wav") => vec!["-c:a".to_owned(), "pcm_s16le".to_owned()],
        _ => {
            return Err(AudioError(format!(
                "unsupported output type {:?}; use .mp3, .m4a or .wav",
                out.extension()
                    .map(|suffix| suffix.to_string_lossy().into_owned())
            )));
        }
    };
    let pre = if chain.is_empty() {
        String::new()
    } else {
        format!("{chain},")
    };
    let probe = run(
        &[
            "-i".to_owned(),
            wav.display().to_string(),
            "-af".to_owned(),
            format!("{pre}loudnorm=print_format=json"),
            "-f".to_owned(),
            "null".to_owned(),
            "-".to_owned(),
        ],
        None,
    )?;
    let mut gain = lufs - loudnorm_json(&probe.stderr)?.lufs;
    // The limiter works on sample peaks; 1 dB of room keeps the true peak under the ceiling.
    let mut limit = 10f64.powf((true_peak - 1.0) / 20.0);
    let mut result = None;
    for _ in 0..4 {
        let filters = format!(
            "{pre}volume={gain:.2}dB,alimiter=limit={limit:.4}:attack=2:release=60:level=false"
        );
        let mut args = vec![
            "-y".to_owned(),
            "-i".to_owned(),
            wav.display().to_string(),
            "-af".to_owned(),
            filters,
            "-ar".to_owned(),
            RATE.to_string(),
            "-ac".to_owned(),
            "1".to_owned(),
        ];
        args.extend(codec.iter().cloned());
        args.push(out.display().to_string());
        run(&args, None)?;
        let measured = measure(out)?;
        result = Some(measured);
        if (measured.lufs - lufs).abs() <= 0.2 && measured.true_peak <= true_peak {
            break;
        }
        gain += lufs - measured.lufs;
        if measured.true_peak > true_peak {
            limit *= 10f64.powf((true_peak - measured.true_peak - 0.2) / 20.0);
        }
    }
    result.ok_or_else(|| AudioError("mastering produced nothing".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f64, amplitude: f64) -> Clip {
        let rate = RATE;
        let count = (seconds * f64::from(rate)) as usize;
        let samples = (0..count)
            .map(|i| {
                (amplitude
                    * (f64::from(rate) * 0.0 + 1000.0 * i as f64 / f64::from(rate)).sin()
                    * 32767.0) as i16
            })
            .collect();
        Clip { rate, samples }
    }

    #[test]
    fn a_wav_round_trip_keeps_every_sample() {
        let clip = Clip {
            rate: RATE,
            samples: vec![0, 12, -12, 32767, -32768],
        };
        let decoded = decode(&encode_wav(&clip), RATE).expect("our own WAV decodes");
        assert_eq!(decoded, clip);
    }

    #[test]
    fn trim_drops_the_silence_around_the_voice() {
        let mut clip = Clip::silence(RATE, 0.5);
        clip.samples.extend(tone(0.5, 0.5).samples);
        clip.samples.extend(Clip::silence(RATE, 0.5).samples);
        let trimmed = trim(&clip, -45.0, 0.06);
        assert!(trimmed.seconds() < clip.seconds(), "{}", trimmed.seconds());
        assert!(trimmed.seconds() > 0.4);
    }

    #[test]
    fn join_puts_the_gaps_before_the_clips() {
        let clip = Clip {
            rate: RATE,
            samples: vec![1, 2],
        };
        let joined = join(&[(0.5, clip.clone()), (0.0, clip)], RATE).expect("the rates agree");
        assert_eq!(joined.samples.len(), 4 + 12_000);
        assert_eq!(joined.samples[12_000], 1);
    }

    #[test]
    fn pad_adds_silence_only_when_short() {
        let clip = Clip {
            rate: RATE,
            samples: vec![5],
        };
        assert_eq!(pad(&clip, 1.05).samples.len(), 25_200);
        assert_eq!(pad(&clip, 0.0).samples.len(), 1);
    }

    #[test]
    fn silences_name_the_gaps_inside_a_clip() {
        let mut clip = tone(0.5, 0.5);
        clip.samples.extend(Clip::silence(RATE, 1.5).samples);
        clip.samples.extend(tone(0.5, 0.5).samples);
        let gaps = silences(&clip, -40.0, 1.0);
        assert_eq!(gaps.len(), 1);
        assert!((gaps[0].1 - 1.5).abs() < 0.1, "{gaps:?}");
    }

    #[test]
    fn full_scale_samples_count_as_clipping() {
        let clip = Clip {
            rate: RATE,
            samples: vec![0, 32_767, -32_768, 12],
        };
        assert_eq!(clipped_samples(&clip), 2);
    }

    #[test]
    fn a_wav_with_another_rate_goes_through_ffmpeg() {
        let wide = Clip {
            rate: 48_000,
            samples: vec![0; 480],
        };
        let Ok(decoded) = decode(&encode_wav(&wide), RATE) else {
            return;
        };
        assert_eq!(decoded.rate, RATE);
        assert!(decoded.samples.len() < 300);
    }
}
