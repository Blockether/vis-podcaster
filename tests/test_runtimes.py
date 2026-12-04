"""Validate the contract and check both runtime entrypoints against the same cases."""

import base64
import inspect
import json
import os
import shutil
import subprocess
import sys
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
from types import SimpleNamespace

import pytest
from blockether import vis
from blockether.vis import _records
from blockether.vis._declare import discover
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

from vis_podcaster import Gates, QwenSpeech
from vis_podcaster.qwen import Voice

ROOT = Path(__file__).resolve().parents[1]
CONTRACT = json.loads((ROOT / "vis-extension.json").read_text())


def package_result(result):
    """Give the result validator the package definitions."""
    return {**result, "$defs": CONTRACT["$defs"]}


FIXTURE = json.loads((ROOT / "babashka/test/resources/podcast-cases.json").read_text())


@pytest.fixture
def entry(monkeypatch):
    spec = spec_from_file_location("podcaster_extension", ROOT / "extension.py")
    module = module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, module)
    spec.loader.exec_module(module)
    return module


def test_contract_schema():
    schema_dir = os.environ.get("VIS_CONTRACT_SCHEMA_DIR")
    if not schema_dir:
        pytest.skip("Set VIS_CONTRACT_SCHEMA_DIR to the Vis shared schema directory.")
    docs = [json.loads(p.read_text()) for p in Path(schema_dir).glob("*.json")]
    registry = Registry().with_resources((doc["$id"], Resource.from_contents(doc)) for doc in docs if "$id" in doc)
    schema = registry.contents("https://vis.blockether.com/schema/extension.json")
    Draft202012Validator(schema, registry=registry).validate(CONTRACT)


def test_contract_matches_python_declaration(entry):
    python = discover(entry).to_declaration()["symbols"][0]["methods"]
    tools = {tool["id"]: tool for tool in CONTRACT["tools"]}
    assert {method["name"] for method in python} == tools.keys()
    for method in python:
        tool = tools[method["name"]]
        signature = inspect.signature(method["fn"])
        assert tool["doc"] == inspect.getdoc(method["fn"])
        for param, spec in zip(signature.parameters.values(), tool["parameters"], strict=True):
            assert spec["name"] == param.name
            assert spec["required"] == (param.default is inspect.Parameter.empty)
            if not spec["required"]:
                assert spec["default"] == param.default
        Draft202012Validator.check_schema(package_result(tool["result"]))


def plain(value):
    """Project Python callback records to their JSON fields, without display text or type names."""
    if isinstance(value, dict):
        return {k: plain(v) for k, v in value.get("__vis_attrs__", value).items()}
    if isinstance(value, list):
        return [plain(v) for v in value]
    return value


class FakeSpeech:
    def __init__(self, workspace):
        self.workspace = workspace

    def voices(self, engine):
        if engine == "missing":
            raise RuntimeError("missing engine")
        return [Voice("ann", "Ann", "en"), Voice("ben", "Ben", "en")] if engine == "pocket-tts-local" else []

    def speak(self, text, *, engine, **kwargs):
        assert engine == "pocket-tts-local" and text == FIXTURE["text"]
        return SimpleNamespace(content=(self.workspace / "sample.wav").read_bytes())

    def transcribe(self, audio, *, engine, **kwargs):
        assert audio and engine in ("parakeet-local", "vibevoice-asr-local")
        return SimpleNamespace(text=FIXTURE["text"])

    def add_voice(self, recording, name, *, transcript=None, language=None, **kwargs):
        data = recording if isinstance(recording, bytes) else Path(recording).read_bytes()
        assert data and transcript == "A sample."
        return Voice("new-ann", name, language, True)

    def update_voice(self, voice_id, *, engine, **changes):
        if not changes:
            raise ValueError("give name, language or transcript")
        assert "transcript" in changes and changes["transcript"] is None
        return Voice(voice_id, changes["name"], "fr", True)

    def remove_voice(self, voice_id, *, engine):
        if voice_id == "broken":
            raise RuntimeError("voice library is unavailable")
        return voice_id == "new-ann"


def python_results(entry, workspace):
    pc = entry.VisPodcaster(
        QwenSpeech(FakeSpeech(workspace), python=workspace / "no-mlx", library=workspace / "voices")
    )
    for case in FIXTURE["calls"]:
        opts = case["opts"].copy()
        if opts.get("gates") is not None:
            opts["gates"] = Gates(**opts["gates"])
        args = case["args"].copy()
        if case["tool"] == "add_voice" and isinstance(args[0], dict):
            args[0] = base64.b64decode(args[0]["__vis_bytes__"], validate=True)
        try:
            result = getattr(pc, case["tool"])(*args, **opts)
        except (OSError, ValueError, RuntimeError) as error:
            yield {"error": str(error)}
        else:
            yield {"value": plain(_records.encode(result))}


@pytest.mark.skipif(any(shutil.which(exe) is None for exe in ("bb", "uv", "ffmpeg")), reason="Needs bb, uv and FFmpeg")
def test_runtime_parity(tmp_path, monkeypatch, entry):
    monkeypatch.setattr(vis.context, "workspace_root", lambda: tmp_path)
    monkeypatch.setattr(vis.activity, "publish", lambda progress: None)
    monkeypatch.setattr(vis.Attachment, "publish", lambda path, *, label, audience: SimpleNamespace(id=label))
    output = subprocess.run(
        ["bb", "-cp", "src:backend:test:test/resources", "-m", "vis-podcaster-bb.core-test", str(tmp_path)],
        cwd=ROOT / "babashka",
        text=True,
        capture_output=True,
        check=True,
        timeout=120,
    )
    babashka = json.loads(output.stdout)
    if (tmp_path / "episode").exists():
        # Give both runtimes a fresh render on the same path.
        shutil.rmtree(tmp_path / "episode")
    python = list(python_results(entry, tmp_path))
    tools = {tool["id"]: tool for tool in CONTRACT["tools"]}
    for case, py, bb in zip(FIXTURE["calls"], python, babashka, strict=True):
        if "error" in case:
            assert case["error"] in py["error"], (case, py)
            assert py == bb, case
            continue
        for result in (py, bb):
            Draft202012Validator(package_result(tools[case["tool"]]["result"])).validate(result["value"])
        if case["tool"] == "render":
            # Time spent computing the audio is machine-dependent; all other fields must match.
            py["value"].pop("render_seconds")
            bb["value"].pop("render_seconds")
        assert py == bb, case
