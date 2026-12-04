"""Load the Python entry with the same declaration the engine supplies."""

import importlib.util
import json
from pathlib import Path

import pytest
from blockether.vis import _extension_bindings
from blockether.vis._declare import discover

ROOT = Path(__file__).resolve().parents[1]


@pytest.fixture
def bound_entry(monkeypatch):
    declaration = json.loads((ROOT / "vis-extension.json").read_text())
    binding = _extension_bindings.PackageBindings(declaration)
    spec = importlib.util.spec_from_file_location("package_entry", ROOT / "extension.py")
    module = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(__import__("sys").modules, spec.name, module)
    token = _extension_bindings.current.set(binding)
    try:
        spec.loader.exec_module(module)
        assert discover(module).to_declaration() == declaration
    finally:
        _extension_bindings.current.reset(token)
    prefix = "tool:podcast."
    tools = {key.removeprefix(prefix): fn for key, fn in binding.callbacks.items() if key.startswith(prefix)}
    return module, tools
