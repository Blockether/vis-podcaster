(ns vis-podcaster-bb.extension
  (:require [vis-podcaster-bb.core :as core]))

(defn- podcast--voices
  [opts]
  (core/voices opts))

(defn- podcast--add-voice
  [recording name opts]
  (core/add-voice recording name opts))

(defn- podcast--update-voice
  [voice-id opts]
  (core/update-voice voice-id opts))

(defn- podcast--remove-voice
  [voice-id]
  (core/remove-voice voice-id))

(defn- podcast--check
  [script]
  (core/check script))

(defn- podcast--render
  [script out-dir opts]
  (core/render script out-dir opts))

(defn- podcast--evaluate
  [audio-file script opts]
  (core/evaluate audio-file script opts))

(defn- podcast--check-series
  [scripts]
  (core/check-series scripts))

(defn- podcast--assemble
  [renders out-file opts]
  (core/assemble renders out-file opts))

(def vis-prompt
  "podcast: Write a script and check it with (podcast/check script). Then use (podcast/render script out-dir). For a series, use (podcast/check-series scripts), then (podcast/assemble render-dirs \"book.m4b\" {:music \"warm\" :speed 1.1}). Music adds a theme and stings. Use :speed 1.1 to make the speech 10% faster. These options also work on one render. Read (doc \"vis-podcaster/podcast\") before the first episode.")

(defn- prompt
  [_env]
  ;; The runtime supplies this text in the bind reply.
  nil)
