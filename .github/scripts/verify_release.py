#!/usr/bin/env python3
"""Checks the published release from the point of view of the in-app updater.

The endpoint is `releases/latest/download/latest.json`, so a draft release, a manifest of another
version, or a platform without a signature all mean "the app can never update itself".
"""

import argparse
import base64
import binascii
import json
import os
import sys
import urllib.error
import urllib.request

UPDATER_URL = "https://github.com/{repo}/releases/latest/download/latest.json"


def request(url: str, method: str = "GET") -> bytes:
    headers = {"Accept": "application/octet-stream"}
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    with urllib.request.urlopen(
        urllib.request.Request(url, method=method, headers=headers)
    ) as response:
        return response.read()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--expected", required=True, help="comma separated platform keys")
    parser.add_argument(
        "--no-download-check", action="store_true", help="skip the HEAD request per bundle"
    )
    args = parser.parse_args()

    payload = json.loads(request(UPDATER_URL.format(repo=args.repo)))
    version = args.tag.removeprefix("v")
    problems = []
    skipped = []

    if payload.get("version") != version:
        problems.append(f"announced version {payload.get('version')!r}, expected {version!r}")
    if not str(payload.get("notes", "")).strip():
        problems.append("release notes are empty")

    platforms = payload.get("platforms") or {}
    for key in args.expected.split(","):
        entry = platforms.get(key)
        if entry is None:
            problems.append(f"platform {key} is missing")
            continue
        signature = str(entry.get("signature", ""))
        try:
            signed = base64.b64decode(signature, validate=True).decode("utf-8")
        except (binascii.Error, UnicodeDecodeError):
            signed = ""
        if "untrusted comment" not in signed:
            problems.append(f"platform {key} has no minisign signature")
        url = str(entry.get("url", ""))
        if not url.startswith("https://"):
            problems.append(f"platform {key} has no download url")
        elif not args.no_download_check:
            try:
                request(url, "HEAD")
            except urllib.error.HTTPError as error:
                # GitHub throttles unauthenticated downloads; the manifest itself is still checked.
                if error.code in (403, 429):
                    skipped.append(f"{key} ({error.code})")
                else:
                    problems.append(f"platform {key} bundle is not downloadable: {error}")
            except OSError as error:
                problems.append(f"platform {key} bundle is not downloadable: {error}")

    if problems:
        print("Updater manifest is broken:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        print(f"Announced platforms: {', '.join(sorted(platforms))}", file=sys.stderr)
        return 1

    if skipped:
        print(f"Download check skipped for {', '.join(skipped)}: GitHub throttled the request.")
    print(f"{args.tag} is announced for {', '.join(sorted(platforms))}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
