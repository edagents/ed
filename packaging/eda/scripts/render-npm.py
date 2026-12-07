#!/usr/bin/env python3
"""Build the npm package directories for an `eda` release.

Writes `@edagents/eda` (a launcher) and one package per platform, each holding the binary taken
from that platform's release archive.
"""

import argparse
import json
import pathlib
import shutil
import tarfile
import zipfile

ROOT = pathlib.Path(__file__).resolve().parents[3]
NPM = ROOT / "packaging/eda/npm"
NAME = "@edagents/eda"
LICENSES = ["LICENSE-MIT", "LICENSE-APACHE"]
NOTICES = "THIRD_PARTY_LICENSES.txt"

# npm's <process.platform>-<process.arch> to the platform in the release asset name.
PLATFORMS = {
    "darwin-arm64": "darwin-arm64",
    "darwin-x64": "darwin-x64",
    "linux-arm64": "linux-arm64",
    "linux-x64": "linux-x64",
    "win32-arm64": "windows-arm64",
    "win32-x64": "windows-x64",
}


def common(name: str, version: str, description: str) -> dict:
    return {
        "name": name,
        "version": version,
        "description": description,
        "license": "MIT OR Apache-2.0",
        "homepage": "https://github.com/edagents/ed",
        # Trusted publishing checks this against the repository that publishes.
        "repository": {"type": "git", "url": "git+https://github.com/edagents/ed.git"},
        "publishConfig": {"access": "public"},
    }


def write_json(path: pathlib.Path, value: dict) -> None:
    path.write_text(json.dumps(value, indent=2) + "\n")


def extract(assets: pathlib.Path, asset: str, directory: pathlib.Path) -> None:
    """Put the binary in `bin/` and the third-party notices next to package.json."""
    windows = asset.startswith("windows-")
    exe = "eda.exe" if windows else "eda"
    (directory / "bin").mkdir(parents=True)
    wanted = {exe: directory / "bin" / exe, NOTICES: directory / NOTICES}
    if windows:
        with zipfile.ZipFile(assets / f"eda-{asset}.zip") as archive:
            for member, target in wanted.items():
                target.write_bytes(archive.read(member))
    else:
        with tarfile.open(assets / f"eda-{asset}.tar.gz") as archive:
            for member, target in wanted.items():
                target.write_bytes(archive.extractfile(member).read())
    (directory / "bin" / exe).chmod(0o755)


def platform_package(version: str, key: str, assets: pathlib.Path, out: pathlib.Path) -> None:
    system, cpu = key.split("-")
    directory = out / f"eda-{key}"
    extract(assets, PLATFORMS[key], directory)
    package = common(f"{NAME}-{key}", version, f"The eda binary for {key}. Install {NAME}.")
    package["os"] = [system]
    package["cpu"] = [cpu]
    if system == "linux":
        package["libc"] = ["glibc"]
    package["files"] = ["bin", NOTICES, *LICENSES]
    write_json(directory / "package.json", package)
    (directory / "README.md").write_text(
        f"# {NAME}-{key}\n\nThe `eda` binary for {key}. Install "
        f"[`{NAME}`](https://www.npmjs.com/package/{NAME}), which picks the right one.\n"
    )
    for name in LICENSES:
        shutil.copy(ROOT / name, directory / name)


def launcher_package(version: str, out: pathlib.Path) -> None:
    directory = out / "eda"
    (directory / "bin").mkdir(parents=True)
    shutil.copy(NPM / "bin/eda.js", directory / "bin/eda.js")
    (directory / "bin/eda.js").chmod(0o755)
    package = common(NAME, version, "Eda, a coding agent for your terminal and your editor.")
    package["keywords"] = ["acp", "agent", "cli", "coding-agent"]
    package["bin"] = {"eda": "bin/eda.js"}
    package["files"] = ["bin", *LICENSES]
    package["engines"] = {"node": ">=18"}
    package["optionalDependencies"] = {f"{NAME}-{key}": version for key in PLATFORMS}
    write_json(directory / "package.json", package)
    shutil.copy(NPM / "README.md", directory / "README.md")
    for name in LICENSES:
        shutil.copy(ROOT / name, directory / name)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--assets", required=True, type=pathlib.Path)
    parser.add_argument("--out", required=True, type=pathlib.Path)
    args = parser.parse_args()

    for key in PLATFORMS:
        platform_package(args.version, key, args.assets, args.out)
    launcher_package(args.version, args.out)


if __name__ == "__main__":
    main()
