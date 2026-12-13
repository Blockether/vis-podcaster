# Details

- You want a short spoken episode on a topic, with two hosts who talk to each other.
- You want each line checked by speech recognition, so that a mispronounced line is recorded again.
- You want to compare your episode with audio from another tool, against the same quality gates.
- You want a series of episodes joined into one audiobook with chapters.

Ask Vis for an episode in a chat, for example: "Make a five-minute podcast about the Broad Street
cholera outbreak." The `podcast` skill then does these steps:

1. It researches the topic, writes the script and checks the facts against sources.
2. It scores the script against ten review criteria, such as hook, roles, listening and ending.
3. It speaks each line, checks it with speech recognition and records it again when the check fails.
4. A second recognizer judges the finished file.

The result is `episode.mp3`, `episode.vtt` subtitles and a quality report. The report gives the word
error rate, the critical facts that the listener hears, loudness and pace. For each missing fact, it
gives the line, the time and what each recognizer heard.

When you change the script and render again, only the changed lines are spoken again, and the judge
hears again only the parts of the episode near them. `changes.mp3` then holds only those lines, so
you can review an edit without the full episode. A render of an unchanged script returns the earlier
result at once.

Cloned voices come from a recording of one speaker: `podcast.add_voice` sends it to the cloning
engine and returns the voice `id`, and the script names that id as a host voice. Clone only a
voice whose owner agrees.
