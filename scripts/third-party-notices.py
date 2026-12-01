#!/usr/bin/env python3
"""Write the Rust/native open-source notices embedded in CLAT and CLAT Desktop.

The document is the MIT text for CLAT itself, then every normal dependency
linked into either shipped binary on a release target. Build and dev
dependencies are not shipped and are omitted. Workspace crates are CLAT's
own code. Run `python3 scripts/third-party-notices.py --check` after a
dependency change; a missing license file fails the script.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
STANDARD = ROOT / "scripts" / "license-texts"
OUTPUT = ROOT / "licenses" / "THIRD-PARTY-NOTICES.txt"
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "aarch64-pc-windows-msvc",
    "x86_64-pc-windows-msvc",
)
ROOTS = {"clat", "clat-desktop"}
FILE_LIMIT = 2_000_000


def metadata(target: str) -> dict:
    command = [
        "cargo",
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--filter-platform",
        target,
    ]
    if "linux" not in target:
        command.extend(
            [
                "--manifest-path",
                str(ROOT / "desktop" / "Cargo.toml"),
                "--features",
                "tauri/custom-protocol",
            ]
        )
    result = subprocess.run(command, check=False, capture_output=True, text=True)
    if result.returncode != 0:
        sys.stderr.write(result.stderr)
        raise SystemExit(f"cargo metadata failed for {target}")
    return json.loads(result.stdout)


def normal_dependency(dep: dict) -> bool:
    return any(kind.get("kind") in (None, "normal") for kind in dep.get("dep_kinds", []))


def reachable(meta: dict) -> set[str]:
    packages = {package["id"]: package for package in meta["packages"]}
    nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    members = set(meta["workspace_members"])
    roots = [
        member
        for member in members
        if packages[member]["name"] in ROOTS and member in nodes
    ]
    if len(roots) != len(ROOTS):
        found = sorted(packages[member]["name"] for member in roots)
        raise SystemExit(f"expected clat and clat-desktop in the resolve, found {found}")
    seen: set[str] = set()
    stack = list(roots)
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if normal_dependency(dep):
                stack.append(dep["pkg"])
    return seen - members


def attribution_files(package: dict) -> list[Path]:
    directory = Path(package["manifest_path"]).parent
    chosen: list[Path] = []
    declared = package.get("license_file")
    if declared:
        candidate = (directory / declared).resolve()
        if candidate.is_file():
            chosen.append(candidate)
    if directory.is_dir():
        for entry in sorted(directory.iterdir()):
            if not entry.is_file() or entry.resolve() in chosen:
                continue
            name = entry.name.lower()
            if name.startswith(
                ("license", "licence", "copying", "notice", "authors", "copyright", "unlicense")
            ):
                chosen.append(entry.resolve())
    return chosen


def read_text(path: Path) -> str:
    if path.stat().st_size > FILE_LIMIT:
        raise SystemExit(f"license file is unexpectedly large: {path}")
    data = path.read_bytes()
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("latin-1")
    return text.replace("\r\n", "\n").replace("\r", "\n").strip()


def license_ids(expression: str) -> list[tuple[str, str | None]]:
    tokens: list[str] = []
    current: list[str] = []
    for character in expression.replace("/", " OR "):
        if character.isalnum() or character in ".-+":
            current.append(character)
        else:
            if current:
                tokens.append("".join(current))
                current = []
            if character in "()":
                tokens.append(character)
    if current:
        tokens.append("".join(current))
    found: list[tuple[str, str | None]] = []
    index = 0
    while index < len(tokens):
        token = tokens[index]
        if token in {"AND", "OR", "(", ")"}:
            index += 1
            continue
        exception = None
        if index + 2 < len(tokens) and tokens[index + 1] == "WITH":
            exception = tokens[index + 2]
            index += 3
        else:
            index += 1
        found.append((token, exception))
    if not found:
        raise SystemExit(f"could not read the license expression: {expression}")
    return found


def standard_text(license_id: str, holders: str) -> str:
    path = STANDARD / f"{license_id}.txt"
    if not path.is_file():
        raise SystemExit(f"no standard text for declared license {license_id}")
    text = read_text(path)
    for placeholder in (
        "<year> <copyright holders>",
        "<year> <owner>",
        "[yyyy] [name of copyright owner]",
    ):
        text = text.replace(placeholder, holders)
    return text


def component_text(package: dict) -> str:
    files = attribution_files(package)
    parts = []
    for path in files:
        body = read_text(path)
        if body:
            parts.append(f"----- {path.name} -----\n{body}")
    if parts:
        return "\n\n".join(parts)
    declared = (package.get("license") or "").strip()
    if not declared:
        raise SystemExit(f"{package['name']} {package['version']} has no license")
    holders = ", ".join(package.get("authors") or []) or f"the copyright holders of {package['name']}"
    parts.append(
        "This package did not ship a license file. "
        "The standard text of its declared license is included below."
    )
    for license_id, exception in license_ids(declared):
        parts.append(standard_text(license_id, holders))
        if exception:
            parts.append(standard_text(exception, holders))
    return "\n\n".join(parts)


def source_line(package: dict) -> str:
    repository = package.get("repository") or ""
    if repository.startswith(("http://", "https://")):
        return repository
    return f"https://crates.io/crates/{package['name']}/{package['version']}"


def render(packages: list[dict]) -> str:
    own = (ROOT / "LICENSE").read_text(encoding="utf-8").replace("\r\n", "\n").strip()
    blocks = [
        "CLAT open-source notices",
        "This document is part of the CLAT program and CLAT Desktop.",
        "It lists CLAT itself and the third-party components linked into those programs.",
        "",
        "=" * 72,
        "CLAT",
        "",
        own,
        "",
        "=" * 72,
        "Third-party components",
        "",
    ]
    seen: dict[str, str] = {}
    for package in packages:
        name = f"{package['name']} {package['version']}"
        authors = ", ".join(package.get("authors") or [])
        declared = (package.get("license") or "").strip() or "see the included text"
        blocks.append(name)
        blocks.append(f"License: {declared}")
        if authors:
            blocks.append(f"Authors: {authors}")
        blocks.append(f"Source: {source_line(package)}")
        body = component_text(package)
        previous = seen.get(body)
        if previous:
            blocks.append(f"The license text matches {previous}.")
        else:
            seen[body] = name
            blocks.append("")
            blocks.append(body)
        blocks.append("")
        blocks.append("-" * 72)
        blocks.append("")
    return "\n".join(blocks).rstrip() + "\n"


def collect() -> str:
    selected: dict[str, dict] = {}
    for target in TARGETS:
        meta = metadata(target)
        packages = {package["id"]: package for package in meta["packages"]}
        for package_id in reachable(meta):
            selected.setdefault(package_id, packages[package_id])
    ordered = sorted(selected.values(), key=lambda package: (package["name"].lower(), package["version"], package["id"]))
    return render(ordered)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    text = collect()
    current = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else None
    if args.check:
        if current != text:
            raise SystemExit(f"{OUTPUT.relative_to(ROOT)} is out of date; regenerate it")
        return
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    if current != text:
        OUTPUT.write_bytes(text.encode("utf-8"))
    print(f"wrote {OUTPUT.relative_to(ROOT)} ({len(text)} bytes)")


if __name__ == "__main__":
    main()
