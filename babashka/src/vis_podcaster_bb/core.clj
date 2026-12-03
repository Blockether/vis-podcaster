(ns vis-podcaster-bb.core
  "Podcast tools for a Babashka session. The standalone backend does the audio work."
  (:require [babashka.fs :as fs]
            [babashka.process :as process]
            [cheshire.core :as json]
            [clojure.java.io :as io]
            [clojure.string :as str]
            [vis.extension :as vis])
  (:import [java.util Base64]))

(def ^:private engine-env
  ["VIS_PODCASTER_QWEN_PYTHON" "VIS_PODCASTER_VOICES"
   "VIS_PODCASTER_MLX_CACHE_GIB" "VIS_PODCASTER_MLX_MEMORY_GIB"])

(defn- service! [symbol & args]
  (if-let [f (resolve symbol)]
    (apply f args)
    (throw (ex-info (str "Update Vis to use the " (name symbol) " service for podcast tools.") {}))))

(defn- speech-options [payload]
  ;; Only the speech operation's own keys are keywords. IDs and text stay unchanged.
  (update-keys payload #(keyword (str/replace % "_" "-"))))

(defn- speech-reply [{:strs [speech payload]}]
  (try
    {:value (service! 'vis.extension/speech! (keyword (str/replace speech "_" "-")) (speech-options payload))}
    (catch Exception e
      {:error (or (ex-message e) "The Vis speech service failed.")})))

(defn- json-key [k]
  (if (keyword? k) (str/replace (name k) "-" "_") k))

(defn- json-value [data]
  (cond
    (bytes? data) {"__vis_bytes__" (.encodeToString (Base64/getEncoder) data)}
    (map? data) (into {} (map (fn [[k v]] [(json-key k) (json-value v)])) data)
    (sequential? data) (mapv json-value data)
    :else data))

(defn- send! [writer data]
  (.write writer (str (json/generate-string (json-value data)) "\n"))
  (.flush writer))

(defn- start! []
  (let [uv (fs/which "uv")
        worker (io/resource "worker.py")]
    (when-not uv
      (throw (ex-info "Install uv to run the standalone podcast backend." {})))
    (when-not worker
      (throw (ex-info "The standalone podcast backend is missing. Install vis-podcaster again." {})))
    (let [env (into {} (keep (fn [k] (when-let [v (vis/getenv k)] [k v]))) engine-env)]
      (process/process [(str uv) "run" "--no-config" "--no-project" "--managed-python" "--python" "3.12"
                        "--" "python" "-I" "-B" (str (io/file worker))]
                       {:extra-env env :err :inherit :shutdown process/destroy-tree}))))

(defn- invoke! [tool args opts]
  (let [workspace (service! 'vis.extension/workspace-root)
        _ (when-not workspace (throw (ex-info "Open a workspace before you use podcast tools." {})))
        proc (start!)]
    (try
      (with-open [reader (io/reader (:out proc) :encoding "UTF-8")
                  writer (io/writer (:in proc) :encoding "UTF-8")]
        (when-not (= {"ready" true} (some-> (.readLine reader) json/parse-string))
          (throw (ex-info "Cannot start the podcast backend. Run `uv python install 3.12` and try again." {})))
        (send! writer {:tool tool :args args :opts opts :workspace (str workspace)})
        (loop []
          (if-let [reply (some-> (.readLine reader) json/parse-string)]
            (cond
              (contains? reply "speech") (do (send! writer (speech-reply reply)) (recur))
              (contains? reply "error") (throw (ex-info (get reply "error") {}))
              (contains? reply "value") (get reply "value")
              :else (throw (ex-info "The podcast backend sent an unknown reply." {})))
            (throw (ex-info "The podcast backend stopped without a reply." {})))))
      (finally (process/destroy-tree proc)))))

(defn voices [opts] (invoke! "voices" [] opts))
(defn add-voice [recording name opts] (invoke! "add_voice" [recording name] opts))
(defn update-voice [voice-id opts] (invoke! "update_voice" [voice-id] opts))
(defn remove-voice [voice-id] (invoke! "remove_voice" [voice-id] {}))
(defn check [script] (invoke! "check" [script] {}))

(defn render [script out-dir opts]
  (let [result (invoke! "render" [script out-dir] opts)
        episode (vis/attach-file! (get result "audio") {:label "Episode" :audience "user"})
        review (when-let [path (get result "review")]
                 (vis/attach-file! path {:label "Changes" :audience "user"}))]
    (assoc result "attachment_id" (get episode "id") "review_attachment_id" (get review "id"))))

(defn evaluate [audio-file script opts] (invoke! "evaluate" [audio-file script] opts))
(defn check-series [scripts] (invoke! "check_series" [scripts] {}))
(defn assemble [renders out-file opts] (invoke! "assemble" [renders out-file] opts))
