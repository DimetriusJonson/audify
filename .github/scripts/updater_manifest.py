#!/usr/bin/env python3
"""Assembles the `latest.json` the in-app updater reads from the GitHub release assets.

The manifest is written by one serialized job instead of by every build: the four build jobs would
otherwise read and rewrite the same asset and drop each other's platforms.
"""

import argparse
import json
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

# Architectures as the bundler names them, mapped to the key the updater plugin looks for.
ARCHES = {
    "amd64": "x86_64",
    "x64": "x86_64",
    "x86_64": "x86_64",
    "arm64": "aarch64",
    "aarch64": "aarch64",
    "armhf": "armv7",
    "armv7": "armv7",
    "i686": "i686",
    "i386": "i686",
    "universal": "universal",
}
# Bundles the updater can install: the file suffix, its platform, and the manifest keys it fills.
# `""` is the bare platform key the plugin picks when no bundle suffix is requested.
BUNDLES = [
    (".app.tar.gz", "darwin", ["", "app"]),
    (".AppImage", "linux", ["", "appimage"]),
    (".deb", "linux", ["deb"]),
    (".rpm", "linux", ["rpm"]),
    ("-setup.exe", "windows", ["", "nsis"]),
    (".msi", "windows", ["msi"]),
]
ARCH_PATTERN = re.compile(
    r"(?:^|[_\-.])(" + "|".join(ARCHES) + r")(?:[_.\-.]|$)", re.IGNORECASE
)


def platform_of(name: str) -> tuple[str, str, list[str]] | None:
    """`platform`, `arch` and the manifest keys of an installable bundle name."""
    for suffix, platform, key_suffixes in BUNDLES:
        if not name.endswith(suffix):
            continue
        match = ARCH_PATTERN.search(name)
        if match is None:
            return None
        return platform, ARCHES[match.group(1).lower()], key_suffixes
    return None


def localised_notes(path: Path, version: str) -> dict[str, str]:
    """`release-notes.json > version`: locale code to text. Empty entries are dropped."""
    if not path.is_file():
        return {}
    notes = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(notes, dict):
        raise SystemExit(f"{path} must hold a JSON object of version to locale texts")
    entry = notes.get(version)
    if entry is None:
        print(f"{path} has no entry for {version}: the manifest announces English notes only.")
        return {}
    if not isinstance(entry, dict):
        raise SystemExit(f"{path}: '{version}' must map locale codes to strings")
    return {
        locale: text.strip()
        for locale, text in entry.items()
        if isinstance(locale, str) and isinstance(text, str) and text.strip()
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--assets", required=True, help="JSON list of {name, url} release assets")
    parser.add_argument("--sigs", required=True, help="directory holding the *.sig files")
    parser.add_argument("--notes-file", required=True)
    parser.add_argument("--notes-i18n", default="release-notes.json")
    parser.add_argument("--version", required=True)
    parser.add_argument("--pub-date", help="ISO timestamp of the release, defaults to now")
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    assets = json.loads(Path(args.assets).read_text(encoding="utf-8"))
    by_name = {asset["name"]: asset["url"] for asset in assets}

    platforms: dict[str, dict[str, str]] = {}
    missing = []
    for sig in sorted(Path(args.sigs).glob("*.sig")):
        bundle_name = sig.name[: -len(".sig")]
        platform = platform_of(bundle_name)
        if platform is None:
            continue
        url = by_name.get(bundle_name)
        if url is None:
            missing.append(bundle_name)
            continue
        signature = sig.read_text(encoding="utf-8").strip()
        name, arch, key_suffixes = platform
        for suffix in key_suffixes:
            key = f"{name}-{arch}" + (f"-{suffix}" if suffix else "")
            platforms[key] = {"signature": signature, "url": url}

    if missing:
        print(f"Signatures without a matching release asset: {', '.join(missing)}", file=sys.stderr)
        return 1
    if not platforms:
        print("No signed bundle found: nothing to announce to the updater.", file=sys.stderr)
        return 1

    notes = Path(args.notes_file).read_text(encoding="utf-8").strip()
    manifest = {
        "version": args.version,
        "notes": notes,
        "pub_date": args.pub_date or datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
        "platforms": platforms,
    }
    notes_i18n = localised_notes(Path(args.notes_i18n), args.version)
    if notes_i18n:
        manifest["notes_i18n"] = notes_i18n

    Path(args.out).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"Wrote {args.out} with platforms: {', '.join(sorted(platforms))}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
