# vis-podcaster

Turn a written dialogue into a mastered two-host podcast episode with Vis speech engines.

## When to use

See [Details](docs/details.md) for when to use the extension, what a render gives you and the voices.

## Requirements

- Vis (`vis-agent`) 0.8.0 or newer and Python 3.12 or newer.
- For the fastest and most natural voices: Apple silicon and a Python with `mlx-audio` at
  `~/.vis/podcaster/mlx-venv/bin/python`, or in `VIS_PODCASTER_QWEN_PYTHON`. Without it, the same
  voices work on `qwen3-tts-local`, but slower.
- A five-minute episode takes about five minutes to render on `qwen3-tts-mlx`.

## Install

```bash
vis-agent extension install Blockether/vis-podcaster --trust
```

Then run `/reload` in Vis.

## Run an episode in `py3`

The `podcast` tools:

| Tool | Result |
|---|---|
| `podcast.check(script)` | The issues, the size and the voice of each host. |
| `podcast.render(script, out_dir)` | The episode, its subtitles and the quality report. |
| `podcast.evaluate(audio_file, script)` | The gates of an audio file that another tool made. |
| `podcast.check_series(scripts)` | The checks of several scripts in one result. |
| `podcast.assemble(renders, out_file)` | One audiobook with chapters, from rendered episodes. |
| `podcast.voices()`, `podcast.add_voice(...)`, `podcast.update_voice(...)`, `podcast.remove_voice(...)` | The voices of this machine. |

A script, an audio file and a folder are paths relative to the workspace root.

```python
check = await podcast.check("episode.json")
print(check)
episode = await podcast.render("episode.json", "out/episode")
print(episode)
```

For a series, check the scripts together, render each episode into its own directory, then join
the renders into one audiobook with chapters:

```python
print(await podcast.check_series(["ep1.json", "ep2.json"]))
book = await podcast.assemble(["out/ep1", "out/ep2"], "out/book.m4b")
print(book)
```

To add music, give a mood: `warm`, `bright` or `calm`. The podcaster composes an original theme and
sting for the book, so the music has no license terms. The theme opens the book and plays quietly
under the first words. The sting plays between the chapters, and the theme closes the book. Music
also works on one render:

```python
book = await podcast.assemble(["out/episode"], "out/episode-music.mp3", music="warm")
```

To use your own music, give a file, such as `music="theme.mp3"`, or a mapping, such as
`{"theme": "theme.mp3", "sting": "sting.wav", "bed": -18}`.

To make the speech faster or slower, give `speed`, such as `speed=1.1` for 10% faster. The pitch
does not change, and the music keeps its tempo.

## From your code

`py3` calls the tools as `await podcast.check("episode.json")`. The SDK calls are synchronous and work inside a Vis extension callback:

```python
from blockether import vis


class Episodes:
    """Check and join episodes of a series."""

    def join(self, folders: list[str], out: str) -> str:
        """Join rendered episodes into one audiobook. Returns its path."""
        book = vis.tools.podcast.assemble(folders, out, music="warm")
        return book.audio


ext = vis.Extension("episodes", description="Episode checks and audiobooks.")
ext.expose(Episodes(), name="episodes")
```

Paths cross the callback boundary as text, so `book.audio`, `book.transcript` and each chapter path are strings. `vis.tools.podcast` raises `vis.errors.NoCall` in code that Vis does not call, and `vis.errors.NotBound` outside Vis.

## Develop

```bash
uv sync --group dev
uv run --group dev pytest
uv run --group dev ruff check src tests
```

## License

Apache License 2.0. See `LICENSE`.
