;; Generate vis-extension.json from a Vis checkout:
;; clojure -X com.blockether.vis.internal.extension.implementation/print-manifest!
;; Add :directory with the package path as an EDN string, and write stdout to vis-extension.json.

(ns vis-podcaster-bb.extension
  (:require [vis-podcaster-bb.core :as core]))

(defn- voices
  "List the voices that hosts can use, by engine. `language` None keeps every language.

An engine that fails is left out. Raises RuntimeError when every engine fails."
  [opts]
  (core/voices opts))

(defn- add-voice
  "Clone a voice from 3 to 30 seconds of one clean speaker.

The voice goes to the `qwen3-tts-mlx` library when MLX is available, else to `pocket-tts-local`.
`transcript` is what the clip says and improves the clone. A voice with the same
name is replaced. Use the returned `id` as a host `voice`."
  [recording name opts]
  (core/add-voice recording name opts))

(defn- update-voice
  "Change the label, language or clip transcript of a cloned voice. The id stays the same.

None keeps a value and \"\" removes it. Raises GatewayError 404 for an unknown voice."
  [voice-id opts]
  (core/update-voice voice-id opts))

(defn- remove-voice
  "Delete a cloned voice. Return False when it does not exist."
  [voice-id]
  (core/remove-voice voice-id))

(defn- check
  "Validate a script and its voices without speaking. Read every issue before you render."
  [script]
  (core/check script))

(defn- render
  "Speak every line, verify it with ASR, retake failed lines, then master and evaluate.

Each line gets up to `max_takes` seeds until its WER is at most `max_wer` and its pace is
plausible; else the best take stays and the line is listed in `unverified`. Takes are cached
in `out_dir/takes` and judge parts in `out_dir/judge`, so a second render speaks and judges
only changed lines. A render with the same script, voices, settings and code, whose takes are
all in the cache, returns the earlier result at once. `force=True` renders again from the
cached takes and lets the judge hear every part again. Writes `episode.mp3`, `episode.vtt` with
speaker tags and `manifest.json`. When the directory has an earlier render, `changes.mp3`
holds only the lines whose audio changed. `progress(done, total, message)` hears each line.
Raises ScriptError for an invalid script or a missing voice."
  [script out-dir opts]
  (core/render script out-dir opts))

(defn- evaluate
  "Measure finished audio from any producer against its script, and list the failed gates.

`script` is an episode or the plain reference text. The judge engine transcribes the file in
parts of at most one minute, cut in pauses: its cost grows faster than the length. WER takes
the better of the written and the spoken form. Facts allow ASR spelling variants of names."
  [audio-file script opts]
  (core/evaluate audio-file script opts))

(defn- check-series
  "Check the scripts of one series together, in order.

Each item is an Episode, a mapping, a script path or JSON text. Reports episodes that open or close with the same four or
more normalized words, a written form that episodes pronounce differently, and a written form that
one episode pronounces while another episode uses it without a pronunciation."
  [scripts]
  (core/check-series scripts))

(defn- assemble
  "Join chapter renders, in order, into one audiobook file with chapter marks.

Each item of `renders` is a render folder, its `manifest.json` or a `Render`; the manifest `title` is the chapter
title, and the `show` of the first manifest `script` is the default book `title`. Each chapter's
`episode-raw.wav` is mastered to `lufs` alone, so every chapter has the same loudness. `gap` seconds
of silence go between chapters; the gap belongs to the chapter before it.
The suffix of `out_file` selects the format: `.mp3` (96 kbit/s, ID3v2.3 chapters) or `.m4b`/`.m4a`
(AAC 80 kbit/s, chapters, faststart). Also writes `<name>.vtt`, with all cues on the book timeline and
one `NOTE` per chapter, and `<name>.chapters.md`. `timeout` limits the final encoding in seconds.
`titles` gives one chapter title for each render, in place of the manifest titles.
`music` adds music: a mood from `music.MOODS` composes an original theme and sting with the book title as
the seed, a file path is a theme, and a `music.Music` or a mapping of its fields gives your own files and
levels. The theme opens the book and stays quietly under the first words; the sting plays in each gap, and
the gap grows to fit it; the theme closes the book. The first chapter mark starts at zero and the last one
includes the closing theme; the cues move with the music.
`speed` changes the tempo of the speech but not its pitch: 1.1 is 10 percent faster. The music keeps its
tempo, and the cues move with the speech.
The same input gives the same files. Raise ValueError for a bad argument or a render that is not complete,
and FileNotFoundError that names the chapter for a missing manifest or raw mix."
  [renders out-file opts]
  (core/assemble renders out-file opts))

{:vis/extension
 {:name "vis-podcaster"
  :version "0.4.1"
  :description "Produce two-host podcasts with Vis speech engines, ASR-verified takes and quality gates."
  :category :workflows
  :alias :podcast
  :prompts {:python "podcast: write a script, check it with podcast.check(script), then podcast.render(script, out_dir). For a series: podcast.check_series(scripts), then podcast.assemble(render_dirs, 'book.m4b'). podcast.assemble(..., music='warm') adds an original theme and stings, and speed=1.1 makes the speech 10% faster. Both also work on one render. Read doc('vis-podcaster/podcast') before the first episode."
            :babashka "podcast: Write a script and check it with (podcast/check script). Then use (podcast/render script out-dir). For a series, use (podcast/check-series scripts), then (podcast/assemble render-dirs \"book.m4b\" {:music \"warm\" :speed 1.1}). Music adds a theme and stings. Use :speed 1.1 to make the speech 10% faster. These options also work on one render. Read (doc \"vis-podcaster/podcast\") before the first episode."}
  :settings []
  :env ["VIS_PODCASTER_QWEN_PYTHON"
        "VIS_PODCASTER_VOICES"
        "VIS_PODCASTER_MLX_CACHE_GIB"
        "VIS_PODCASTER_MLX_MEMORY_GIB"]
  :skills [{:path "skills/podcast" :settings false}]
  :implementations {:python {:entry "extension.py"}}
  :tools [{:id :voices
           :fn #'voices
           :parameters [{:name :engine
                         :type [:string :null]
                         :required false
                         :doc "Limit results to this speech engine."
                         :default nil}
                        {:name :language
                         :type [:string :null]
                         :required false
                         :doc "Language code. For voices, null keeps every language."
                         :default "en"}]
           :result {:type "array"
                    :items {:type "object"
                            :properties {:id {:type "string"}
                                         :label {:type "string"}
                                         :engine {:type "string"}
                                         :language {:anyOf [{:type "string"}
                                                            {:type "null"}]}
                                         :is_imported {:type "boolean"}}
                            :required ["id"
                                       "label"
                                       "engine"
                                       "language"
                                       "is_imported"]
                            :additionalProperties false}}}
          {:id :add-voice
           :fn #'add-voice
           :parameters [{:name :recording
                         :type [:string :object]
                         :required true
                         :doc "Path or audio bytes from a recording of one speaker (3 to 30 seconds)."}
                        {:name :name
                         :type :string
                         :required true
                         :doc "Label for the voice."}
                        {:name :transcript
                         :type [:string :null]
                         :required false
                         :doc "Words in the recorded speech."
                         :default nil}
                        {:name :language
                         :type :string
                         :required false
                         :doc "Language code. For voices, null keeps every language."
                         :default "en"}]
           :result {:type "object"
                    :properties {:id {:type "string"}
                                 :label {:type "string"}
                                 :engine {:type "string"}
                                 :language {:anyOf [{:type "string"} {:type "null"}]}
                                 :is_imported {:type "boolean"}}
                    :required ["id" "label" "engine" "language" "is_imported"]
                    :additionalProperties false}}
          {:id :update-voice
           :fn #'update-voice
           :parameters [{:name :voice-id
                         :type :string
                         :required true
                         :doc "ID of the added voice."}
                        {:name :name
                         :type [:string :null]
                         :required false
                         :doc "Label for the voice."
                         :default nil}
                        {:name :language
                         :type [:string :null]
                         :required false
                         :doc "Language code. For voices, null keeps every language."
                         :default nil}
                        {:name :transcript
                         :type [:string :null]
                         :required false
                         :doc "Words in the recorded speech."
                         :default nil}]
           :result {:type "object"
                    :properties {:id {:type "string"}
                                 :label {:type "string"}
                                 :engine {:type "string"}
                                 :language {:anyOf [{:type "string"} {:type "null"}]}
                                 :is_imported {:type "boolean"}}
                    :required ["id" "label" "engine" "language" "is_imported"]
                    :additionalProperties false}}
          {:id :remove-voice
           :fn #'remove-voice
           :parameters [{:name :voice-id
                         :type :string
                         :required true
                         :doc "ID of the added voice."}]
           :result {:type "boolean"}}
          {:id :check
           :fn #'check
           :parameters [{:name :script
                         :type [:string :object]
                         :required true
                         :doc "Episode object, JSON text, or path to an episode script. For evaluate, plain reference text is also accepted."}]
           :result {:type "object"
                    :properties {:is_ready {:type "boolean"}
                                 :issues {:type "array"
                                          :items {:type "object"
                                                  :properties {:severity {:enum ["error"
                                                                                 "warning"]}
                                                               :where {:type "string"}
                                                               :message {:type "string"}}
                                                  :required ["severity"
                                                             "where"
                                                             "message"]
                                                  :additionalProperties false}}
                                 :words {:type "integer"}
                                 :minutes {:type "number"}
                                 :voices {:type "object"
                                          :additionalProperties {:type "string"}}
                                 :errors {:type "array"
                                          :items {:type "object"
                                                  :properties {:severity {:enum ["error"
                                                                                 "warning"]}
                                                               :where {:type "string"}
                                                               :message {:type "string"}}
                                                  :required ["severity"
                                                             "where"
                                                             "message"]
                                                  :additionalProperties false}}}
                    :required ["is_ready"
                               "issues"
                               "words"
                               "minutes"
                               "voices"
                               "errors"]
                    :additionalProperties false}}
          {:id :render
           :fn #'render
           :parameters [{:name :script
                         :type [:string :object]
                         :required true
                         :doc "Episode object, JSON text, or path to an episode script. For evaluate, plain reference text is also accepted."}
                        {:name :out-dir
                         :type :string
                         :required true
                         :doc "Directory for the episode and its cache."}
                        {:name :max-takes
                         :type :integer
                         :required false
                         :doc "Maximum number of speech takes per line."
                         :default 3}
                        {:name :max-wer
                         :type :number
                         :required false
                         :doc "Maximum word error rate for a line."
                         :default 0.08}
                        {:name :gates
                         :type [:object :null]
                         :required false
                         :doc "Override named quality thresholds; null uses the defaults."
                         :default nil}
                        {:name :force
                         :type :boolean
                         :required false
                         :doc "Master again and run the judge again, but keep cached takes."
                         :default false}]
           :result {:type "object"
                    :properties {:audio {:type "string"}
                                 :transcript {:type "string"}
                                 :manifest {:type "string"}
                                 :takes {:type "array"
                                         :items {:type "object"
                                                 :properties {:line {:type "integer"}
                                                              :speaker {:type "string"}
                                                              :text {:type "string"}
                                                              :engine {:type "string"}
                                                              :voice {:type "string"}
                                                              :seed {:type "integer"}
                                                              :attempts {:type "integer"}
                                                              :wer {:type "number"}
                                                              :heard {:type "string"}
                                                              :start {:type "number"}
                                                              :end {:type "number"}
                                                              :is_verified {:type "boolean"}
                                                              :is_cached {:type "boolean"}
                                                              :pace {:type "number"}
                                                              :heard_by {:type "string"}
                                                              :key {:type "string"}
                                                              :problem {:type "string"}}
                                                 :required ["line"
                                                            "speaker"
                                                            "text"
                                                            "engine"
                                                            "voice"
                                                            "seed"
                                                            "attempts"
                                                            "wer"
                                                            "heard"
                                                            "start"
                                                            "end"
                                                            "is_verified"
                                                            "is_cached"
                                                            "pace"
                                                            "heard_by"
                                                            "key"
                                                            "problem"]
                                                 :additionalProperties false}}
                                 :retakes {:type "integer"}
                                 :unverified {:type "array" :items {:type "integer"}}
                                 :render_seconds {:type "number"}
                                 :quality {:type "object"
                                           :properties {:wer {:type "number"}
                                                        :reference_words {:type "integer"}
                                                        :facts_heard {:type "integer"}
                                                        :facts_total {:type "integer"}
                                                        :missing_facts {:type "array"
                                                                        :items {:type "string"}}
                                                        :lufs {:type "number"}
                                                        :true_peak {:type "number"}
                                                        :lra {:type "number"}
                                                        :seconds {:type "number"}
                                                        :words_per_minute {:type "number"}
                                                        :longest_pause {:type "number"}
                                                        :long_pauses {:type "integer"}
                                                        :clipped_samples {:type "integer"}
                                                        :failures {:type "array"
                                                                   :items {:type "string"}}
                                                        :transcript {:type "string"}
                                                        :facts {:type "array"
                                                                :items {:type "object"
                                                                        :properties {:fact {:type "string"}
                                                                                     :heard_by {:type "array"
                                                                                                :items {:type "string"}}
                                                                                     :line {:anyOf [{:type "integer"}
                                                                                                    {:type "null"}]}
                                                                                     :start {:anyOf [{:type "number"}
                                                                                                     {:type "null"}]}
                                                                                     :end {:anyOf [{:type "number"}
                                                                                                   {:type "null"}]}
                                                                                     :judge_heard {:type "string"}
                                                                                     :take_heard {:type "string"}
                                                                                     :is_heard {:type "boolean"}}
                                                                        :required ["fact"
                                                                                   "heard_by"
                                                                                   "line"
                                                                                   "start"
                                                                                   "end"
                                                                                   "judge_heard"
                                                                                   "take_heard"
                                                                                   "is_heard"]
                                                                        :additionalProperties false}}
                                                        :parts {:type "array"
                                                                :items {:type "object"
                                                                        :properties {:first_line {:type "integer"}
                                                                                     :last_line {:type "integer"}
                                                                                     :start {:type "number"}
                                                                                     :end {:type "number"}
                                                                                     :heard {:type "string"}
                                                                                     :reference_words {:type "integer"}
                                                                                     :errors {:type "integer"}
                                                                                     :wer {:type "number"}
                                                                                     :is_cached {:type "boolean"}}
                                                                        :required ["first_line"
                                                                                   "last_line"
                                                                                   "start"
                                                                                   "end"
                                                                                   "heard"
                                                                                   "reference_words"
                                                                                   "errors"
                                                                                   "wer"
                                                                                   "is_cached"]
                                                                        :additionalProperties false}}
                                                        :is_passed {:type "boolean"}
                                                        :fact_recall {:type "number"}}
                                           :required ["wer"
                                                      "reference_words"
                                                      "facts_heard"
                                                      "facts_total"
                                                      "missing_facts"
                                                      "lufs"
                                                      "true_peak"
                                                      "lra"
                                                      "seconds"
                                                      "words_per_minute"
                                                      "longest_pause"
                                                      "long_pauses"
                                                      "clipped_samples"
                                                      "failures"
                                                      "transcript"
                                                      "facts"
                                                      "parts"
                                                      "is_passed"
                                                      "fact_recall"]
                                           :additionalProperties false}
                                 :attachment_id {:anyOf [{:type "string"}
                                                         {:type "null"}]}
                                 :review_attachment_id {:anyOf [{:type "string"}
                                                                {:type "null"}]}
                                 :changed {:type "array" :items {:type "integer"}}
                                 :review {:anyOf [{:type "string"} {:type "null"}]}
                                 :is_skipped {:type "boolean"}}
                    :required ["audio"
                               "transcript"
                               "manifest"
                               "takes"
                               "retakes"
                               "unverified"
                               "render_seconds"
                               "quality"
                               "attachment_id"
                               "review_attachment_id"
                               "changed"
                               "review"
                               "is_skipped"]
                    :additionalProperties false}}
          {:id :evaluate
           :fn #'evaluate
           :parameters [{:name :audio-file
                         :type :string
                         :required true
                         :doc "Path to the audio to measure."}
                        {:name :script
                         :type [:string :object]
                         :required true
                         :doc "Episode object, JSON text, or path to an episode script. For evaluate, plain reference text is also accepted."}
                        {:name :gates
                         :type [:object :null]
                         :required false
                         :doc "Override named quality thresholds; null uses the defaults."
                         :default nil}
                        {:name :timeout
                         :type :number
                         :required false
                         :doc "Time limit in seconds."
                         :default 3600}]
           :result {:type "object"
                    :properties {:wer {:type "number"}
                                 :reference_words {:type "integer"}
                                 :facts_heard {:type "integer"}
                                 :facts_total {:type "integer"}
                                 :missing_facts {:type "array"
                                                 :items {:type "string"}}
                                 :lufs {:type "number"}
                                 :true_peak {:type "number"}
                                 :lra {:type "number"}
                                 :seconds {:type "number"}
                                 :words_per_minute {:type "number"}
                                 :longest_pause {:type "number"}
                                 :long_pauses {:type "integer"}
                                 :clipped_samples {:type "integer"}
                                 :failures {:type "array" :items {:type "string"}}
                                 :transcript {:type "string"}
                                 :facts {:type "array"
                                         :items {:type "object"
                                                 :properties {:fact {:type "string"}
                                                              :heard_by {:type "array"
                                                                         :items {:type "string"}}
                                                              :line {:anyOf [{:type "integer"}
                                                                             {:type "null"}]}
                                                              :start {:anyOf [{:type "number"}
                                                                              {:type "null"}]}
                                                              :end {:anyOf [{:type "number"}
                                                                            {:type "null"}]}
                                                              :judge_heard {:type "string"}
                                                              :take_heard {:type "string"}
                                                              :is_heard {:type "boolean"}}
                                                 :required ["fact"
                                                            "heard_by"
                                                            "line"
                                                            "start"
                                                            "end"
                                                            "judge_heard"
                                                            "take_heard"
                                                            "is_heard"]
                                                 :additionalProperties false}}
                                 :parts {:type "array"
                                         :items {:type "object"
                                                 :properties {:first_line {:type "integer"}
                                                              :last_line {:type "integer"}
                                                              :start {:type "number"}
                                                              :end {:type "number"}
                                                              :heard {:type "string"}
                                                              :reference_words {:type "integer"}
                                                              :errors {:type "integer"}
                                                              :wer {:type "number"}
                                                              :is_cached {:type "boolean"}}
                                                 :required ["first_line"
                                                            "last_line"
                                                            "start"
                                                            "end"
                                                            "heard"
                                                            "reference_words"
                                                            "errors"
                                                            "wer"
                                                            "is_cached"]
                                                 :additionalProperties false}}
                                 :is_passed {:type "boolean"}
                                 :fact_recall {:type "number"}}
                    :required ["wer"
                               "reference_words"
                               "facts_heard"
                               "facts_total"
                               "missing_facts"
                               "lufs"
                               "true_peak"
                               "lra"
                               "seconds"
                               "words_per_minute"
                               "longest_pause"
                               "long_pauses"
                               "clipped_samples"
                               "failures"
                               "transcript"
                               "facts"
                               "parts"
                               "is_passed"
                               "fact_recall"]
                    :additionalProperties false}}
          {:id :check-series
           :fn #'check-series
           :parameters [{:name :scripts
                         :type :array
                         :required true
                         :doc "Episode objects, JSON text or script paths in series order."}]
           :result {:type "object"
                    :properties {:issues {:type "array"
                                          :items {:type "object"
                                                  :properties {:kind {:enum ["opener"
                                                                             "closer"
                                                                             "pronunciation_conflict"
                                                                             "pronunciation_missing"]}
                                                               :episodes {:type "array"
                                                                          :items {:type "string"}}
                                                               :message {:type "string"}}
                                                  :required ["kind"
                                                             "episodes"
                                                             "message"]
                                                  :additionalProperties false}}
                                 :is_passed {:type "boolean"}}
                    :required ["issues" "is_passed"]
                    :additionalProperties false}}
          {:id :assemble
           :fn #'assemble
           :parameters [{:name :renders
                         :type :array
                         :required true
                         :doc "Render folders or manifest paths in chapter order."}
                        {:name :out-file
                         :type :string
                         :required true
                         :doc "Path to the MP3, M4B or M4A book."}
                        {:name :gap
                         :type :number
                         :required false
                         :doc "Seconds of silence between chapters."
                         :default 1.6}
                        {:name :lufs
                         :type :number
                         :required false
                         :doc "Target chapter loudness in LUFS."
                         :default -16.0}
                        {:name :title
                         :type [:string :null]
                         :required false
                         :doc "Book title. Null uses the show name from the first render."
                         :default nil}
                        {:name :artist
                         :type [:string :null]
                         :required false
                         :doc "Book artist. Null omits it."
                         :default nil}
                        {:name :titles
                         :type [:array :null]
                         :required false
                         :doc "One custom title per chapter."
                         :default nil}
                        {:name :music
                         :type [:string :object :null]
                         :required false
                         :doc "Mood, theme file, or map with theme and sting files and levels."
                         :default nil}
                        {:name :speed
                         :type :number
                         :required false
                         :doc "Playback tempo multiplier for speech."
                         :default 1.0}
                        {:name :timeout
                         :type :number
                         :required false
                         :doc "Time limit in seconds."
                         :default 1800}]
           :result {:type "object"
                    :properties {:audio {:type "string"}
                                 :transcript {:type "string"}
                                 :chapters {:type "array"
                                            :items {:type "object"
                                                    :properties {:title {:type "string"}
                                                                 :start {:type "number"}
                                                                 :end {:type "number"}
                                                                 :source {:type "string"}}
                                                    :required ["title"
                                                               "start"
                                                               "end"
                                                               "source"]
                                                    :additionalProperties false}}
                                 :seconds {:type "number"}
                                 :loudness {:type "object"
                                            :properties {:lufs {:type "number"}
                                                         :true_peak {:type "number"}
                                                         :lra {:type "number"}}
                                            :required ["lufs" "true_peak" "lra"]
                                            :additionalProperties false}}
                    :required ["audio" "transcript" "chapters" "seconds" "loudness"]
                    :additionalProperties false}}]}}
