#!/usr/bin/env python3
"""Write the Scoop manifest for an `eda` release.

Reads the SHA-256 files the build job writes next to the two Windows zips.
"""

import argparse
import json
import pathlib
import re
import sys

REPO = "https://github.com/edagents/ed"
# Scoop's architecture name to the platform in the asset name.
ARCHITECTURES = {"64bit": "windows-x64", "arm64": "windows-arm64"}


def sha256_of(sums: pathlib.Path, platform: str) -> str:
    value = (sums / f"eda-{platform}.zip.sha256").read_text().strip()
    if not re.fullmatch(r"[0-9a-f]{64}", value):
        sys.exit(f"eda-{platform}.zip.sha256 does not hold a SHA-256: {value!r}")
    return value


def manifest(version: str, sums: pathlib.Path) -> dict:
    return {
        "version": version,
        "description": "Eda, a coding agent for your terminal and your editor",
        "homepage": REPO,
        "license": "MIT|Apache-2.0",
        "architecture": {
            arch: {
                "url": f"{REPO}/releases/download/cli-v{version}/eda-{platform}.zip",
                "hash": sha256_of(sums, platform),
            }
            for arch, platform in ARCHITECTURES.items()
        },
        "bin": "eda.exe",
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--sums", required=True, type=pathlib.Path)
    parser.add_argument("--out", required=True, type=pathlib.Path)
    args = parser.parse_args()

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(manifest(args.version, args.sums), indent=4) + "\n")


if __name__ == "__main__":
    main()
