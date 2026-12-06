#!/usr/bin/env python3
"""Check an `eda` release before anything is built or published.

Prints the version from crates/ed-cli/Cargo.toml. With --tag the tag must be cli-v<version>.
With --publish the tag is required. The changelog must have a section for
the version; --notes writes that section to a file, to use as release notes.
"""

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[3]


def version_of(manifest: str) -> str:
    package = manifest.split("[package]", 1)[1].split("\n[", 1)[0]
    return re.search(r'^version = "([^"]+)"', package, re.MULTILINE).group(1)


def notes_for(changelog: str, version: str) -> str:
    match = re.search(
        rf"^## {re.escape(version)}[ \t]*\n(.*?)(?=^## |\Z)", changelog, re.MULTILINE | re.DOTALL
    )
    return match.group(1).strip() if match else ""


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", default="")
    parser.add_argument("--publish", default="false", choices=["true", "false"])
    parser.add_argument("--notes", type=pathlib.Path)
    args = parser.parse_args()

    version = version_of((ROOT / "crates/ed-cli/Cargo.toml").read_text())
    if args.tag and args.tag != f"cli-v{version}":
        sys.exit(f"tag {args.tag} does not match crates/ed-cli version {version}")
    if args.publish == "true":
        if not args.tag:
            sys.exit("publishing needs a tag")
    notes = notes_for((ROOT / "packaging/eda/CHANGELOG.md").read_text(), version)
    if not notes:
        sys.exit(f"packaging/eda/CHANGELOG.md has no section for {version}")
    if args.notes:
        args.notes.write_text(notes + "\n")
    print(version)


if __name__ == "__main__":
    main()
