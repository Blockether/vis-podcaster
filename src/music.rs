//! Podcast music: an original theme and sting from a seed, and the shapes that put music around speech.
//!
//! The music is made note by note, so it is new for each seed and has no license terms.

use crate::audio::{self, RATE};
use crate::pipeline::PipelineError;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The moods that compose original music.
pub const MOODS: [&str; 3] = ["warm", "bright", "calm"];

const DUCK: f64 = 0.35;
const DIP: f64 = 0.15;
const HOLD: f64 = 3.0;
const FADE: f64 = 3.0;
const EDGE: f64 = 0.02;
const STING_ROOM: f64 = 0.6;
const OUTRO_PAUSE: f64 = 1.0;
const OUTRO_FADE: f64 = 3.0;

/// The music of a book. `theme` and `sting` are audio files that FFmpeg reads; None leaves that place silent.
#[derive(Debug, Clone, PartialEq)]
pub struct Music {
    pub theme: Option<PathBuf>,
    pub sting: Option<PathBuf>,
    pub lead: f64,
    pub bed: f64,
    pub outro: f64,
    pub level: f64,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            theme: None,
            sting: None,
            lead: 5.0,
            bed: -15.0,
            outro: 30.0,
            level: -3.0,
        }
    }
}

/// How one mood sounds.
struct Style {
    bpm: f64,
    arp: bool,
    pad: bool,
    drums: bool,
}

fn style_of(mood: &str) -> Option<Style> {
    match mood {
        "warm" => Some(Style {
            bpm: 92.0,
            arp: false,
            pad: false,
            drums: true,
        }),
        "bright" => Some(Style {
            bpm: 112.0,
            arp: true,
            pad: false,
            drums: true,
        }),
        "calm" => Some(Style {
            bpm: 74.0,
            arp: true,
            pad: true,
            drums: false,
        }),
        _ => None,
    }
}

/// A 64-bit state for a small deterministic generator: the same seed gives the same music.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }

    /// A number from -1 to 1.
    fn wobble(&mut self) -> f64 {
        (self.next() % 2001) as f64 / 1000.0 - 1.0
    }
}

fn hz(midi: i32) -> f64 {
    440.0 * 2f64.powf((f64::from(midi) - 69.0) / 12.0)
}

/// One note: a sine with the listed harmonic weights, fading out over the note.
fn tone(midi: i32, seconds: f64, partials: &[f64], decay: f64, gain: f64) -> Vec<f64> {
    let count = (seconds * f64::from(RATE)) as usize;
    let frequency = hz(midi);
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        let t = k as f64 / f64::from(RATE);
        let mut value = 0.0;
        for (h, weight) in partials.iter().enumerate() {
            if *weight != 0.0 {
                value += weight * (std::f64::consts::TAU * (h as f64 + 1.0) * frequency * t).sin();
            }
        }
        let attack = (t / 0.01).min(1.0);
        out.push(gain * value * attack * (-t / decay).exp());
    }
    out
}

fn place(buffer: &mut [f64], at: f64, note: &[f64], gain: f64) {
    let start = ((at * f64::from(RATE)).max(0.0)) as usize;
    if start >= buffer.len() {
        return;
    }
    let end = (start + note.len()).min(buffer.len());
    for (i, value) in note.iter().enumerate().take(end - start) {
        buffer[start + i] += gain * value;
    }
}

/// The chord tones of one bar, as MIDI notes above `low`.
fn chord_tones(root: i32, minor: bool, sevenths: bool, low: i32) -> Vec<i32> {
    let mut steps = vec![0, if minor { 3 } else { 4 }, 7];
    if sevenths {
        steps.push(if minor { 10 } else { 11 });
    }
    let mut tones: Vec<i32> = steps
        .into_iter()
        .map(|step| low + (root + step - low).rem_euclid(12))
        .collect();
    tones.sort_unstable();
    tones
}

const PROGRESSIONS: [[(i32, bool); 4]; 4] = [
    [(0, false), (9, true), (5, false), (7, false)],
    [(0, false), (7, false), (9, true), (5, false)],
    [(9, true), (5, false), (0, false), (7, false)],
    [(0, false), (5, false), (9, true), (7, false)],
];
const CADENCE: [(i32, bool); 3] = [(5, false), (7, false), (0, false)];
const PENTATONIC: [i32; 5] = [0, 2, 4, 7, 9];
const BELL: [f64; 4] = [1.0, 0.42, 0.16, 0.06];
const KEYS: [f64; 4] = [1.0, 0.16, 0.05, 0.02];
const BASS: [f64; 3] = [1.0, 0.42, 0.14];

/// Write an original `theme.wav` and `sting.wav` into `folder` and return their [`Music`].
pub fn compose(folder: &Path, mood: &str, seed: i64) -> Result<Music, PipelineError> {
    let style = style_of(mood).ok_or_else(|| {
        PipelineError::Argument(format!(
            "unknown mood {mood:?}; use one of {}",
            MOODS.join(", ")
        ))
    })?;
    std::fs::create_dir_all(folder)?;
    let mut rng = Rng(mix(&format!("{mood}:{seed}")));
    let key: i32 = rng.pick(&[0_i32, 2, 3, 5, 7, 8, 10]);
    let beat = 60.0 / style.bpm;
    let bar = 4.0 * beat;
    let progression = rng.pick(&PROGRESSIONS);
    let mut chords: Vec<(i32, bool)> = progression.to_vec();
    chords.push(progression[0]);
    chords.extend(CADENCE);
    let scale: Vec<i32> = (72..89)
        .filter(|m| {
            (m - key).rem_euclid(12) % 12 == 0
                || PENTATONIC.contains(&((m - key).rem_euclid(12) % 12))
        })
        .collect();
    let scale: Vec<i32> = if scale.is_empty() {
        (72..89).collect()
    } else {
        scale
    };
    let melody = phrase(&mut rng, &scale, key, None);
    let theme = theme_of(&style, &mut rng, key, beat, bar, &chords, &scale, &melody);
    let sting = sting_of(&style, &mut rng, key, beat, &melody, &scale);
    let theme_path = folder.join("theme.wav");
    let sting_path = folder.join("sting.wav");
    write_music(&theme, &theme_path)?;
    write_music(&sting, &sting_path)?;
    Ok(Music {
        theme: Some(theme_path),
        sting: Some(sting_path),
        lead: 2.0 * bar,
        ..Music::default()
    })
}

fn mix(seed: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in seed.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

/// A short melody: four notes of the scale that walk from a chord tone and land on one.
fn phrase(rng: &mut Rng, scale: &[i32], key: i32, last: Option<[i32; 2]>) -> Vec<(f64, f64, i32)> {
    let homes: Vec<usize> = scale
        .iter()
        .enumerate()
        .filter(|(_, m)| matches!((*m - key).rem_euclid(12), 0 | 4 | 7))
        .map(|(i, _)| i)
        .collect();
    let mut at = homes
        .get(rng.below(homes.len().max(1)))
        .copied()
        .unwrap_or(0);
    let rhythm = rng.pick(&[
        [(0.0, 1.0), (1.0, 0.5), (1.5, 0.5), (2.0, 2.0)],
        [(0.0, 0.5), (0.5, 0.5), (1.0, 1.0), (2.0, 0.5)],
        [(0.0, 1.5), (1.5, 0.5), (2.0, 1.0), (3.0, 1.0)],
    ]);
    let mut notes = Vec::new();
    for (start, length) in rhythm {
        notes.push((start, length, scale[at]));
        let step = rng.pick(&[-2i32, -1, 1, 1, 2]);
        at = (at as i32 + step).clamp(0, scale.len() as i32 - 1) as usize;
    }
    if let Some([a, b]) = last
        && let Some(last_note) = notes.last_mut()
    {
        let home = scale
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                (*m - key).rem_euclid(12) == a % 12 || (*m - key).rem_euclid(12) == b % 12
            })
            .min_by_key(|(_, m)| (**m - last_note.2).abs())
            .map(|(_, m)| *m);
        if let Some(home) = home {
            last_note.2 = home;
        }
    }
    notes
}

#[expect(
    clippy::too_many_arguments,
    reason = "one theme needs its style, its chords and its melody"
)]
fn theme_of(
    style: &Style,
    rng: &mut Rng,
    key: i32,
    beat: f64,
    bar: f64,
    chords: &[(i32, bool)],
    _scale: &[i32],
    melody: &[(f64, f64, i32)],
) -> Vec<f64> {
    let mut buffer = vec![0.0; ((8.0 * bar + 3.0) * f64::from(RATE)) as usize];
    for (b, chord) in chords.iter().enumerate() {
        let t0 = b as f64 * bar;
        let last = b == 7;
        let hits: &[(f64, f64)] = if last {
            &[(0.0, 4.0 * beat + 2.0)]
        } else {
            &[(0.0, 2.5 * beat), (2.5 * beat, 1.5 * beat)]
        };
        for (at, length) in hits {
            for midi in chord_tones(key + chord.0, chord.1, false, 55) {
                let note = tone(midi, *length, &KEYS, 1.1, 1.0);
                place(&mut buffer, t0 + at + rng.wobble() * 0.006, &note, 0.2);
            }
        }
        let root = 40 + (key + chord.0 - 40).rem_euclid(12);
        let line: Vec<(f64, f64, i32)> = if last {
            vec![(0.0, 4.0 * beat + 1.5, root)]
        } else {
            vec![
                (0.0, 1.5 * beat, root),
                (2.0 * beat, 1.5 * beat, root),
                (3.5 * beat, 0.5 * beat, root + 7),
            ]
        };
        for (at, length, midi) in line {
            let note = tone(midi, length, &BASS, 0.3, 1.0);
            place(&mut buffer, t0 + at, &note, 0.34);
        }
        if style.pad {
            for midi in chord_tones(key + chord.0, chord.1, true, 55) {
                let note = tone(midi, bar + if last { 2.0 } else { 0.3 }, &BASS, 4.0, 1.0);
                place(&mut buffer, t0, &note, 0.06);
            }
        }
        if style.arp && (2..7).contains(&b) {
            let tones = chord_tones(key + chord.0, chord.1, false, 62);
            let mut order = tones.clone();
            order.extend(
                tones
                    .iter()
                    .rev()
                    .skip(1)
                    .take(tones.len().saturating_sub(2))
                    .copied(),
            );
            for k in 0..8 {
                let midi = order[k % order.len()];
                let note = tone(midi, 0.6, &KEYS, 0.35, 1.0);
                let gain = 0.16 * (0.85 + 0.15 * (rng.wobble() + 1.0) / 2.0);
                place(&mut buffer, t0 + k as f64 * beat / 2.0, &note, gain);
            }
        }
        if style.drums {
            drums(&mut buffer, rng, t0, b, beat, style.bpm);
        }
    }
    for b in [0usize, 6] {
        for (start, length, midi) in melody {
            let note = tone(*midi, (*length * beat + 0.6).max(1.2), &BELL, 0.85, 1.0);
            place(&mut buffer, b as f64 * bar + start * beat, &note, 0.18);
        }
    }
    buffer
}

fn drums(buffer: &mut [f64], rng: &mut Rng, t0: f64, b: usize, beat: f64, bpm: f64) {
    for k in 0..8 {
        let count = (0.08 * f64::from(RATE)) as usize;
        let hit: Vec<f64> = (0..count)
            .map(|i| {
                rng.wobble()
                    * (2.0 * std::f64::consts::PI * 2600.0 * i as f64 / f64::from(RATE)).sin()
                    * (-(i as f64) / (f64::from(RATE) * 0.016)).exp()
            })
            .collect();
        let gain = if k % 2 == 0 { 0.1 } else { 0.07 } * if b >= 2 { 1.0 } else { 0.6 };
        place(buffer, t0 + k as f64 * beat / 2.0, &hit, gain);
    }
    if b < 2 {
        return;
    }
    let kicks: &[f64] = if bpm > 100.0 {
        &[0.0, 2.0, 2.5]
    } else {
        &[0.0, 2.0]
    };
    for at in kicks {
        let count = (0.4 * f64::from(RATE)) as usize;
        let mut phase = 0.0;
        let mut hit = Vec::with_capacity(count);
        for i in 0..count {
            let t = i as f64 / f64::from(RATE);
            phase += std::f64::consts::TAU * (46.0 + 95.0 * (-t / 0.03).exp()) / f64::from(RATE);
            hit.push(phase.sin() * (-t / 0.17).exp());
        }
        place(buffer, t0 + at * beat, &hit, 0.45);
    }
}

fn sting_of(
    style: &Style,
    rng: &mut Rng,
    key: i32,
    beat: f64,
    melody: &[(f64, f64, i32)],
    scale: &[i32],
) -> Vec<f64> {
    let mut buffer = vec![0.0; ((2.0 * beat + 2.2) * f64::from(RATE)) as usize];
    for midi in chord_tones(key, false, false, 55) {
        let note = tone(midi, 2.0 * beat + 1.8, &KEYS, 1.1, 1.0);
        place(&mut buffer, 0.0, &note, 0.2);
    }
    let root = 40 + (key - 40).rem_euclid(12);
    let bass = tone(root, 2.0 * beat + 1.2, &BASS, 0.4, 1.0);
    place(&mut buffer, 0.0, &bass, 0.34);
    if style.drums {
        let count = (0.4 * f64::from(RATE)) as usize;
        let kick: Vec<f64> = (0..count)
            .map(|i| (-(i as f64) / (f64::from(RATE) * 0.17)).exp())
            .collect();
        place(&mut buffer, 0.0, &kick, 0.4);
    }
    for (start, _, midi) in melody.iter().filter(|note| note.0 < 2.0) {
        let note = tone(*midi, 1.4, &BELL, 0.85, 1.0);
        place(&mut buffer, start * beat, &note, 0.18);
    }
    if let Some(tonic) = scale.iter().find(|m| (*m - key).rem_euclid(12) == 0) {
        let note = tone(*tonic, 1.9, &BELL, 0.9, 1.0);
        place(&mut buffer, 2.0 * beat, &note, 0.2);
    }
    let _ = rng;
    buffer
}

/// Write a full-scale-safe 16-bit mono WAV, a whole file or nothing.
fn write_music(buffer: &[f64], out: &Path) -> Result<(), PipelineError> {
    let peak = buffer
        .iter()
        .fold(0.0f64, |peak, value| peak.max(value.abs()))
        .max(1e-9);
    let scale = 0.5 * 32_767.0 / peak;
    let samples: Vec<i16> = buffer.iter().map(|value| (value * scale) as i16).collect();
    audio::write_wav(
        out,
        &audio::Clip {
            rate: RATE,
            samples,
        },
    )?;
    Ok(())
}

/// Return the [`Music`] that `value` asks for, or None for no music.
pub fn resolve(
    value: Option<&Value>,
    folder: &Path,
    seed: &str,
) -> Result<Option<Music>, PipelineError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let music = match value {
        Value::Null => return Ok(None),
        Value::String(mood) if MOODS.contains(&mood.as_str()) => {
            compose(folder, mood, mix(seed) as i64)?
        }
        Value::String(path) => Music {
            theme: Some(crate::script::expand(path)),
            ..Music::default()
        },
        Value::Object(rows) => {
            let known = [
                "theme", "sting", "lead", "bed", "outro", "level", "mood", "seed",
            ];
            if let Some(unknown) = rows.keys().find(|key| !known.contains(&key.as_str())) {
                return Err(PipelineError::Argument(format!(
                    "unknown music key {unknown:?}; use mood, seed, {}",
                    known[..6].join(", ")
                )));
            }
            let base = match rows.get("mood").and_then(Value::as_str) {
                Some(mood) => {
                    let seed = match rows.get("seed").and_then(Value::as_i64) {
                        Some(number) => number,
                        None => mix(seed) as i64,
                    };
                    compose(folder, mood, seed)?
                }
                None => Music::default(),
            };
            let number = |key: &str, fallback: f64| {
                rows.get(key).and_then(Value::as_f64).unwrap_or(fallback)
            };
            Music {
                theme: rows
                    .get("theme")
                    .and_then(Value::as_str)
                    .map(crate::script::expand)
                    .or(base.theme),
                sting: rows
                    .get("sting")
                    .and_then(Value::as_str)
                    .map(crate::script::expand)
                    .or(base.sting),
                lead: number("lead", base.lead),
                bed: number("bed", base.bed),
                outro: number("outro", base.outro),
                level: number("level", base.level),
            }
        }
        other => {
            return Err(PipelineError::Argument(format!(
                "music must be a mood ({}), a file, a mapping or null, not {other}",
                MOODS.join(", ")
            )));
        }
    };
    for (name, path) in [("theme", &music.theme), ("sting", &music.sting)] {
        if let Some(path) = path
            && !path.is_file()
        {
            let hint = if name == "theme" && matches!(value, Value::String(_)) {
                format!("; a mood is one of {}", MOODS.join(", "))
            } else {
                String::new()
            };
            return Err(PipelineError::Argument(format!(
                "music {name} file {:?} does not exist{hint}",
                path.display().to_string()
            )));
        }
    }
    if music.lead < 0.0 || music.outro < 0.0 {
        return Err(PipelineError::Argument(format!(
            "lead and outro must be zero or more seconds, not {} and {}",
            music.lead, music.outro
        )));
    }
    if music.bed > 0.0 {
        return Err(PipelineError::Argument(format!(
            "bed must be zero or less dB, not {}",
            music.bed
        )));
    }
    Ok(Some(music))
}

/// The opening of `theme`: full level until the first word at frame `onset`, then `bed` dB lower, then a fade.
#[must_use]
pub fn opening(theme: &[i16], onset: usize, bed: f64) -> Vec<i16> {
    let low = 10f64.powf(bed / 20.0);
    let start = onset.saturating_sub((DUCK * f64::from(RATE)) as usize);
    let dip = onset + (DIP * f64::from(RATE)) as usize;
    let hold_end = onset + (HOLD * f64::from(RATE)) as usize;
    let fade = (FADE * f64::from(RATE)) as usize;
    let end = theme.len().min(hold_end + fade);
    let mut out = theme[..end].to_vec();
    for (k, sample) in out.iter_mut().enumerate() {
        if k < start {
            continue;
        }
        let gain = if k < dip {
            let span = (dip - start).max(1) as f64;
            1.0 - (1.0 - low)
                * (0.5 - 0.5 * (std::f64::consts::PI * (k - start) as f64 / span).cos())
        } else if k < hold_end {
            low
        } else {
            low * (0.5
                + 0.5 * (std::f64::consts::PI * (k - hold_end) as f64 / fade.max(1) as f64).cos())
        };
        *sample = (f64::from(*sample) * gain) as i16;
    }
    soft_edges(out)
}

/// The closing of a book: a short pause, then `theme` from its start, cut to `seconds` with a fade.
#[must_use]
pub fn closing(theme: &[i16], seconds: f64) -> Vec<i16> {
    let limit = (seconds * f64::from(RATE)) as usize;
    let mut part = theme[..theme.len().min(limit)].to_vec();
    if theme.len() > limit {
        let fade = part.len().min((OUTRO_FADE * f64::from(RATE)) as usize);
        for k in 0..fade {
            let at = part.len() - fade + k;
            let gain = 0.5 + 0.5 * (std::f64::consts::PI * k as f64 / fade.max(1) as f64).cos();
            part[at] = (f64::from(part[at]) * gain) as i16;
        }
    }
    let mut out = vec![0; (OUTRO_PAUSE * f64::from(RATE)) as usize];
    out.extend(soft_edges(part));
    out
}

/// The gap between two chapters: `frames` of silence, or longer with the sting in its middle.
#[must_use]
pub fn between(sting: Option<&[i16]>, frames: usize) -> Vec<i16> {
    let Some(sting) = sting.filter(|sting| !sting.is_empty()) else {
        return vec![0; frames];
    };
    let room = (STING_ROOM * f64::from(RATE)) as usize;
    let mut out = vec![0; frames.max(2 * room + sting.len())];
    let placed = soft_edges(sting.to_vec());
    out[room..room + placed.len()].copy_from_slice(&placed);
    out
}

/// Fade the first and last [`EDGE`] seconds, so no click occurs at a cut.
fn soft_edges(mut clip: Vec<i16>) -> Vec<i16> {
    let n = (clip.len() / 2).min((EDGE * f64::from(RATE)) as usize);
    for k in 0..n {
        clip[k] = (f64::from(clip[k]) * k as f64 / n as f64) as i16;
        let last = clip.len() - 1 - k;
        clip[last] = (f64::from(clip[last]) * k as f64 / n as f64) as i16;
    }
    clip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_theme() {
        let folder =
            std::env::temp_dir().join(format!("vis-podcaster-music-{}", std::process::id()));
        let first = compose(&folder, "warm", 7).expect("warm is a mood");
        let bytes =
            std::fs::read(first.theme.clone().expect("a theme")).expect("the theme is written");
        let second = compose(&folder, "warm", 7).expect("warm is a mood");
        let again = std::fs::read(second.theme.expect("a theme")).expect("the theme is written");
        assert_eq!(bytes, again);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_unknown_mood_is_refused() {
        let folder = std::env::temp_dir().join("vis-podcaster-music-unknown");
        assert!(compose(&folder, "loud", 1).is_err());
    }

    #[test]
    fn a_gap_grows_to_hold_the_sting() {
        let sting = vec![1000i16; 24_000];
        let gap = between(Some(&sting), 4000);
        assert!(gap.len() > 4000);
        assert!(gap[gap.len() / 2] > 0);
    }
}
