# Review a rendered episode

Run `podcast.evaluate` on the finished episode. Compare what you hear with the script,
not just the score. Listen to the opening, every flagged time and each edited line.
Use `changes.mp3` and `review.json` to check a revision.

## Speech

- Use `podcast.voices` to check the selected voices. The default engine is
  `supertonic-local`. Use `zonos3-local` for a voice you have permission to clone.
- Set the episode language. Write dates, units and abbreviations as the hosts would say them.
- The default word error rate limit is 5%. All critical facts must survive the mix.
  Compare each flagged line with its take and listen for names, numbers and negation.
  Both the take check and the mix judge use `gigaam-local` by default. They can make
  the same mistake. Do not treat agreement as independent proof.
- If a take is wrong, shorten the line or change its pronunciation and render again.
  Keep the take cache. If only the transcript is wrong, note that in the review.

## Mix

Aim for -16 LUFS (within 1 LU), true peak at most -1 dBTP and no clipped samples.
Check that both hosts are clear over the music. The default pace is 120 to 190 words
per minute, with pauses no longer than two seconds. Check cuts and chapter boundaries
by ear. Do not lower the gates just to pass. Disclose that the voices are synthetic.
