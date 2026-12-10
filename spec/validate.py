# /// script
# requires-python = ">=3.12"
# dependencies = ["jsonschema>=4.23", "pyyaml>=6"]
# ///
"""Check recorded swgoh.gg responses against the response schemas in openapi.yaml.

Usage: uv run spec/validate.py [CAPTURE_DIR]

With no argument the newest capture under vectors/ is used. Every swgoh.gg response the capture
saved, error responses included, is checked against the schema the spec gives for its path and
status. Exits non-zero if any does not fit, which means the spec no longer describes what swgoh.gg
sent.
"""

import gzip
import json
import re
import sys
from pathlib import Path
from typing import Any

import yaml
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
from referencing.jsonschema import DRAFT202012

ROOT = Path(__file__).resolve().parent.parent
SPEC_URI = "urn:swgoh-gg-bridge:openapi"
MAX_ERRORS_SHOWN = 5


def resolve(spec: dict[str, Any], node: dict[str, Any]) -> dict[str, Any]:
    """Follow local `$ref`s until reaching the object they name."""
    while "$ref" in node:
        target: Any = spec
        for part in node["$ref"].removeprefix("#/").split("/"):
            target = target[part]
        node = target
    return node


def response_schema(
    spec: dict[str, Any], path: str, status: int
) -> dict[str, Any] | None:
    """The JSON schema the spec gives for a concrete request path and status, if it gives one."""
    for template, item in spec["paths"].items():
        pattern = re.sub(r"\\\{[^}]+\\\}", "[^/]+", re.escape(template))
        if not re.fullmatch(pattern, path):
            continue
        responses = item["get"]["responses"]
        if str(status) not in responses:
            return None
        content = resolve(spec, responses[str(status)]).get("content", {})
        return content.get("application/json", {}).get("schema")
    return None


def main() -> int:
    captures = sorted(
        path.parent for path in (ROOT / "vectors").glob("*/manifest.json")
    )
    capture = (
        Path(sys.argv[1]) if len(sys.argv) > 1 else (captures[-1] if captures else None)
    )
    if capture is None:
        print("no capture under vectors/")
        return 1
    spec: dict[str, Any] = yaml.safe_load((ROOT / "spec" / "openapi.yaml").read_text())
    registry = Registry().with_resource(
        SPEC_URI, Resource(contents=spec, specification=DRAFT202012)
    )
    manifest: dict[str, Any] = json.loads((capture / "manifest.json").read_text())

    checked = failed = 0
    for entry in manifest["entries"]:
        if entry["side"] != "gg" or not entry["file"]:
            continue
        label = f"{entry['status']} {entry['path']}"
        schema = response_schema(spec, entry["path"], entry["status"])
        if not schema:
            print(f"{label}: no schema in the spec yet")
            continue
        # Local references are relative to the spec document, not to the extracted schema.
        schema = json.loads(json.dumps(schema).replace('"#/', f'"{SPEC_URI}#/'))
        body = json.loads(gzip.decompress((capture / entry["file"]).read_bytes()))
        errors = list(Draft202012Validator(schema, registry=registry).iter_errors(body))
        checked += 1
        failed += bool(errors)
        print(f"{label}: {f'{len(errors)} error(s)' if errors else 'ok'}")
        for error in errors[:MAX_ERRORS_SHOWN]:
            print(f"    at {list(error.absolute_path)}: {error.message[:160]}")
    print(
        f"{checked} recorded response(s) checked against {capture.name}, {failed} did not fit"
    )
    return 1 if failed or not checked else 0


if __name__ == "__main__":
    sys.exit(main())
