(ns vis-podcaster-bb.core-test
  (:require [babashka.fs :as fs]
            [babashka.process :as process]
            [cheshire.core :as json]
            [clojure.java.io :as io]
            [clojure.string :as str]
            [clojure.test :refer [deftest is run-tests testing]]
            [vis-podcaster-bb.core :as podcast]
            [vis.extension :as vis])
  (:import [java.util Base64]))

(def ^:private fixture (json/parse-string (slurp (io/resource "podcast-cases.json"))))
(defn- declared-tools []
  (let [contract (json/parse-string (slurp "../vis-extension.json" :encoding "UTF-8") true)
        [entry ns-name] (str/split (get-in contract [:implementations :babashka]) #"#" 2)]
    (load-file (str "../" entry))
    (into {}
          (for [{:keys [namespace methods]} (:groups contract)
                 {:keys [id] :as tool} methods
                :let [id (str/replace id "_" "-")
                      handler-var (ns-resolve (symbol ns-name) (symbol (str namespace "--" id)))]]
            [(keyword id) (assoc tool :fn handler-var)]))))

(def ^:private tools
  (declared-tools))

(defn- voice [id label language imported]
  {"id" id "label" label "language" language "is_imported" imported})

(defn- speech [workspace op payload]
  (case op
    :voices (case (:engine payload)
              "pocket-tts-local" [(voice "ann" "Ann" "en" false) (voice "ben" "Ben" "en" false)]
              "missing" (throw (ex-info "missing engine" {}))
              [])
    :speak (do (assert (= "pocket-tts-local" (:engine payload)))
               (assert (= (get fixture "text") (:text payload)))
               {"base64" (.encodeToString (Base64/getEncoder) (fs/read-all-bytes (fs/path workspace "sample.wav")))})
    :transcribe (do (assert (< 0 (count (:base64 payload))))
                    (assert (#{"parakeet-local" "vibevoice-asr-local"} (:engine payload)))
                    {"text" (get fixture "text")})
    :add-voice (do (assert (= "A sample." (:transcript payload)))
                   (assert (< 0 (count (:base64 payload))))
                   (voice "new-ann" (:name payload) (:language payload) true))
    :update-voice (do (assert (and (contains? payload :transcript) (nil? (:transcript payload))))
                      (voice (:voice-id payload) (:name payload) "fr" true))
    :remove-voice (case (:voice-id payload)
                    "new-ann" true
                    "broken" (throw (ex-info "voice library is unavailable" {}))
                    false)))

(defn- host [workspace op payload]
  (case op
    :env (when (= "VIS_PODCASTER_QWEN_PYTHON" payload) (str (fs/path workspace "no-mlx")))
    :workspace-root workspace
    :speech (let [[op opts] payload] (speech workspace (keyword op) opts))
    :attach (do (assert (= "user" (:audience payload)))
                (assert (fs/regular-file? (:path payload)))
                {"id" (:label payload)})))

(defn- call-tool [{:strs [tool args opts]}]
  (let [{:keys [fn parameters]} (get tools (keyword (str/replace tool "_" "-")))
        opts (update-keys opts #(keyword (str/replace % "_" "-")))
        values (cond-> args (some (complement :required) parameters) (conj opts))]
    (try
      {"value" (apply fn values)}
      (catch Exception e {"error" (ex-message e)}))))

(defn- prepare! [workspace]
  (spit (io/file workspace "script.json") (json/generate-string (get fixture "script")))
  (process/shell ["ffmpeg" "-hide_banner" "-nostdin" "-loglevel" "error" "-y" "-f" "lavfi" "-i"
                  "sine=frequency=220:sample_rate=24000:duration=2.2" (str (fs/path workspace "sample.wav"))]))

(defn- results [workspace]
  (binding [vis/*host-call* (partial host workspace)]
    (mapv call-tool (get fixture "calls"))))

(deftest standalone-tools
  (fs/with-temp-dir [workspace {}]
    (prepare! (str workspace))
    (let [answers (results (str workspace))]
      (is (= (count (get fixture "calls")) (count answers)))
      (doseq [[call answer] (map vector (get fixture "calls") answers)]
        (testing (pr-str call)
          (if-let [expected (get call "error")]
            (is (str/includes? (get answer "error" "") expected) (pr-str answer))
            (is (contains? answer "value") (pr-str answer)))))
      (let [value #(get-in answers [% "value"])]
        (is (= ["ann" "ben"] (mapv #(get % "id") (value 0))))
        (is (= "New Ann" (get (value 2) "label")))
        (is (= "Ann of Paris" (get (value 4) "label")))
        (is (true? (value 6)))
        (is (false? (value 7)))
        (is (true? (get (value 9) "is_ready")))
        (is (false? (get (value 10) "is_ready")))
        (is (= "Episode" (get (value 11) "attachment_id")))
        (is (fs/regular-file? (get (value 11) "audio")))
        (is (number? (get (value 13) "wer")))
        (is (seq (get (value 15) "issues")))
        (is (fs/regular-file? (get (value 17) "audio")))
        (is (true? (get (value 19) "is_skipped")))
        (is (= "New Ann" (get (value 20) "label")))))))

(deftest missing-host-services-fail-closed
  (let [original resolve]
    (with-redefs [resolve #(when-not (= % 'vis.extension/workspace-root) (original %))]
      (is (thrown-with-msg? Exception #"Update Vis.*workspace-root" (podcast/check {}))))))

(defn -main [& [workspace]]
  (if workspace
    (do (prepare! workspace) (println (json/generate-string (results workspace))))
    (let [{:keys [fail error]} (run-tests 'vis-podcaster-bb.core-test)]
      (when (pos? (+ fail error)) (System/exit 1)))))
