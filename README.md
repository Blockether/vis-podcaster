# vis-podcaster

A Vis extension that turns a script into a two-host podcast: it speaks every line, checks
each take with speech recognition, retakes the lines that fail, masters the mix against
loudness and pace gates, and writes the episode, its transcript and its subtitles. A series
of episodes becomes one audiobook with chapters and original music.

The tool reads `skills/podcast/SKILL.md` before the first episode; that file is the manual.

## Tools

`podcast.check`, `podcast.render`, `podcast.evaluate`, `podcast.check_series`,
`podcast.assemble`, `podcast.voices`, `podcast.add_voice`, `podcast.update_voice`,
`podcast.remove_voice`.

The extension alias is `podcast`. The binary is `bin/vis-podcaster`; it speaks the extension
protocol on stdin and stdout, and `vis-podcaster manifest` writes `vis-extension.json`.

## Speech

All speech goes through the host `speech` service, so the engines are the ones Vis installs:

| Use | Engine | Value |
| --- | --- | --- |
| Speech | `supertonic-local` | `VIS_PODCASTER_TTS_ENGINE` |
| Cloned voices | `zonos3-local` | `VIS_PODCASTER_CLONING_ENGINE` |
| Take check | `gigaam-local` | `VIS_PODCASTER_ASR_ENGINE` |
| Mix judge | `gigaam-local` | `VIS_PODCASTER_JUDGE_ENGINE` |

A host in the script may name its engine, so one episode can mix engines. Nothing else in the
code names an engine, so a new engine needs no change here.

## Gates

`max_wer` 0.05, `min_fact_recall` 1, `target_lufs` -16 with a tolerance of 1 LU,
`max_true_peak` -1 dBTP, `min_wpm` 120, `max_wpm` 190, `max_pause` 2 s, `max_clipped` 0.
`podcast.render` and `podcast.evaluate` take `gates` to override them.

## Files

A render writes `episode.mp3`, `episode.vtt`, `transcript.md`, `manifest.json` and, when a
line changed, `changes.mp3` plus `review.json`. `takes/` and `judge/` cache the verified
takes, so the next run speaks only the lines that changed.

## Permissions

The package asks for three things, and the person sees them at install:

| Kind | What | Why |
| --- | --- | --- |
| `files` | `${workspace}` read and write | Read the script, write the episode, its takes and its manifest |
| `env` | the four `VIS_PODCASTER_*` names | Choose the engines per host |
| `executables` | `ffmpeg`, jailed | Decode, master and encode the audio |

## Build, test and package

```sh
cargo fmt --check
cargo clippy --locked --all-targets -j2 -- -D warnings
cargo test --locked --all-targets -j2       # unit tests, the craft rules, one scripted render
cargo run --locked --features manifest -j2 -- manifest --check
```

`vis-extension.json` is generated from the tools, so `manifest --check` fails when they drift.
A release builds `bin/vis-podcaster` for `darwin-arm64` and `linux-x64`, packs the declaration,
the worker and `skills/` at the archive root, and attaches the archives and a
`vis-extension-release.json` index to the release.

FFmpeg must be on `PATH`; it decodes, masters and encodes the audio.
