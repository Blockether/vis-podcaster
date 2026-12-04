(ns vis-podcaster-bb.extension
  (:require [vis-podcaster-bb.core :as core]))

(defn- voices
  [opts]
  (core/voices opts))

(defn- add-voice
  [recording name opts]
  (core/add-voice recording name opts))

(defn- update-voice
  [voice-id opts]
  (core/update-voice voice-id opts))

(defn- remove-voice
  [voice-id]
  (core/remove-voice voice-id))

(defn- check
  [script]
  (core/check script))

(defn- render
  [script out-dir opts]
  (core/render script out-dir opts))

(defn- evaluate
  [audio-file script opts]
  (core/evaluate audio-file script opts))

(defn- check-series
  [scripts]
  (core/check-series scripts))

(defn- assemble
  [renders out-file opts]
  (core/assemble renders out-file opts))
