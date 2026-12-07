#!/usr/bin/env python3
"""Lay out the NuGet tool project for an `eda` release.

Copies the launcher project and puts each release archive's binary in `native/<rid>/`.
"""

import argparse
import pathlib
import shutil
import tarfile
import zipfile

NUGET = pathlib.Path(__file__).resolve().parents[1] / "nuget"
NOTICES = "THIRD_PARTY_LICENSES.txt"

# .NET runtime identifier to the platform in the release asset name.
PLATFORMS = {
    "linux-arm64": "linux-arm64",
    "linux-x64": "linux-x64",
    "osx-arm64": "darwin-arm64",
    "osx-x64": "darwin-x64",
    "win-arm64": "windows-arm64",
    "win-x64": "windows-x64",
}


def binary_and_notices(assets: pathlib.Path, asset: str) -> tuple[str, bytes, bytes]:
    if asset.startswith("windows-"):
        with zipfile.ZipFile(assets / f"eda-{asset}.zip") as archive:
            return "eda.exe", archive.read("eda.exe"), archive.read(NOTICES)
    with tarfile.open(assets / f"eda-{asset}.tar.gz") as archive:
        return "eda", archive.extractfile("eda").read(), archive.extractfile(NOTICES).read()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--assets", required=True, type=pathlib.Path)
    parser.add_argument("--out", required=True, type=pathlib.Path)
    args = parser.parse_args()

    shutil.copytree(NUGET, args.out, ignore=shutil.ignore_patterns("bin", "obj", "native"))
    for rid, asset in PLATFORMS.items():
        name, binary, notices = binary_and_notices(args.assets, asset)
        directory = args.out / "native" / rid
        directory.mkdir(parents=True)
        (directory / name).write_bytes(binary)
        (args.out / NOTICES).write_bytes(notices)


if __name__ == "__main__":
    main()
