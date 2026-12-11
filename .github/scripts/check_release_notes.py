#!/usr/bin/env python3
"""Validates `release-notes.json` and warns when the version being released has no entry.

The file holds the localized release notes the updater banner shows (`latest.json > notes_i18n`),
keyed by app version:

    {"0.6.4": {"en": "Faster sharing.", "ru": "Быстрая публикация."}}

A missing entry is not fatal: the banner falls back to `notes`, i.e. the release body, so the
release still works - only the localized text is lost.
"""

import argparse
import json
from pathlib import Path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--file", default="release-notes.json")
    parser.add_argument("--version", help="warn when this version has no entry")
    args = parser.parse_args()

    path = Path(args.file)
    if not path.is_file():
        print(f"::error::{args.file} is missing: localized release notes cannot be built.")
        return 1

    notes = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(notes, dict):
        print(f"::error::{args.file} must hold a JSON object of version to locale texts.")
        return 1

    for version, locales in notes.items():
        if not isinstance(version, str) or not isinstance(locales, dict):
            print(f"::error::{args.file}: '{version}' must map locale codes to strings.")
            return 1
        for locale, text in locales.items():
            if not isinstance(locale, str) or not isinstance(text, str) or not text.strip():
                print(f"::error::{args.file}: '{version}.{locale}' is not a non-empty string.")
                return 1

    if args.version and args.version not in notes:
        print(
            f"::warning::no release notes for v{args.version}: every locale falls back to the "
            "English release body."
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
