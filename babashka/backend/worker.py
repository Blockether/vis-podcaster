"""Standalone podcast backend for the Babashka tools. Standard library only."""

from __future__ import annotations

import base64
import json
import math
import sys
from dataclasses import fields, is_dataclass
from pathlib import Path
from types import SimpleNamespace

# Isolated Python does not add the script directory to its import path.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from vis_podcaster import Gates, Podcaster, QwenSpeech, series
from vis_podcaster.paths import workspace_music, workspace_value
from vis_podcaster.qwen import _GatewaySpeech


def send(message):
    print(json.dumps(message, allow_nan=False), flush=True)


def speech(op, **payload):
    send({"speech": op, "payload": payload})
    reply = json.loads(sys.stdin.readline())
    if "error" in reply:
        raise RuntimeError(reply["error"])
    return reply["value"]


def encoded(data):
    return base64.b64encode(data).decode("ascii")


class Speech:
    """Use the Babashka extension host for the speech that Vis provides."""

    def voices(self, engine=None):
        return [_GatewaySpeech._voice(row) for row in speech("voices", engine=engine)]

    def speak(self, text, *, voice=None, engine=None, seed=None, timeout=600):
        result = speech("speak", text=text, voice=voice, engine=engine, seed=seed, timeout=timeout)
        return SimpleNamespace(content=base64.b64decode(result["base64"], validate=True))

    def transcribe(self, audio, *, engine=None, timeout=600):
        result = speech("transcribe", base64=encoded(audio), engine=engine, timeout=timeout)
        return SimpleNamespace(text=result["text"])

    def add_voice(self, recording, name, *, language=None, transcript=None, engine="pocket-tts-local"):
        data = recording if isinstance(recording, bytes) else Path(recording).read_bytes()
        return _GatewaySpeech._voice(
            speech(
                "add_voice", base64=encoded(data), name=name, language=language, transcript=transcript, engine=engine
            )
        )

    def update_voice(self, voice_id, *, engine="pocket-tts-local", **changes):
        if not changes:
            raise ValueError("give name, language or transcript")
        return _GatewaySpeech._voice(speech("update_voice", voice_id=voice_id, engine=engine, **changes))

    def remove_voice(self, voice_id, *, engine="pocket-tts-local"):
        return speech("remove_voice", voice_id=voice_id, engine=engine)


def wire(value):
    """Send the fields and derived properties from each public record as data."""
    if is_dataclass(value):
        attrs = {f.name: getattr(value, f.name) for f in fields(value)}
        attrs.update((k, getattr(value, k)) for k, v in vars(type(value)).items() if isinstance(v, property))
        return wire(attrs)
    if isinstance(value, Path):
        return str(value)
    if isinstance(value, dict):
        return {k: wire(v) for k, v in value.items()}
    if isinstance(value, (tuple, list)):
        return [wire(v) for v in value]
    if isinstance(value, float) and not math.isfinite(value):
        raise ValueError("callback results require finite numbers")
    return value


def call(tool, args, opts, workspace):
    """Use the same path rules and pipeline as the Python entrypoint."""

    def here(value):
        return workspace_value(value, lambda: Path(workspace))

    if tool == "assemble":
        renders, target = args
        opts["music"] = workspace_music(opts.get("music"), lambda: Path(workspace))
        return series.assemble([here(r) for r in renders], here(target), **opts)
    if tool == "check_series":
        return series.check_series([here(s) for s in args[0]])

    podcaster = Podcaster(QwenSpeech(Speech()))
    try:
        if tool == "voices":
            return podcaster.voices(**opts)
        if tool == "add_voice":
            recording, name = args
            if isinstance(recording, dict) and set(recording) == {"__vis_bytes__"}:
                recording = base64.b64decode(recording["__vis_bytes__"], validate=True)
            return podcaster.add_voice(here(recording), name, **opts)
        if tool == "update_voice":
            return podcaster.update_voice(*args, **opts)
        if tool == "remove_voice":
            return podcaster.remove_voice(*args)
        if tool == "check":
            return podcaster.check(here(args[0]))
        if tool in ("render", "evaluate"):
            if opts.get("gates") is not None:
                opts["gates"] = Gates(**opts["gates"])
            method = podcaster.render if tool == "render" else podcaster.evaluate
            return method(*(here(arg) for arg in args), **opts)
        raise ValueError(f"unknown podcast tool {tool!r}")
    finally:
        podcaster._api.close()


def main():
    send({"ready": True})
    try:
        result = wire(call(**json.loads(sys.stdin.readline())))
    except Exception as error:  # noqa: BLE001 - send tool errors through the protocol
        send({"error": str(error) or type(error).__name__})
    else:
        send({"value": result})


if __name__ == "__main__":
    main()
