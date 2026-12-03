"""Resolve tool inputs against the Vis session workspace."""

from pathlib import Path

from vis_podcaster import music


def workspace_value(value, workspace_root):
    """Resolve a relative path against the session workspace; keep JSON text, mappings and bytes."""
    if isinstance(value, str) and not value.lstrip().startswith("{"):
        path = Path(value).expanduser()
        return str(path if path.is_absolute() else workspace_root() / path)
    return value


def workspace_music(value, workspace_root):
    """Resolve the files of a music argument against the session workspace; keep moods and other values."""
    if isinstance(value, str) and value not in music.MOODS:
        return workspace_value(value, workspace_root)
    if isinstance(value, dict):
        return {
            k: workspace_value(v, workspace_root) if k in ("theme", "sting") and isinstance(v, str) else v
            for k, v in value.items()
        }
    return value
