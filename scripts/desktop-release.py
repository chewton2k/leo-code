import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import subprocess


VERSION = r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
DIST = Path("dist")
PACKAGE_VERSION = r'(?m)(^\[package\]\n[^\[]*?^version = ")(?P<version>[^"]+)("$)'
LOCK_VERSION = r'(?m)(^name = "leo-code"\nversion = ")(?P<version>[^"]+)("$)'


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def set_version(path, pattern, version):
    contents, count = re.subn(pattern, lambda match: match[1] + version + match[3], path.read_text())
    if count != 1:
        raise ValueError(f"Expected one leo-code version in {path}")
    path.write_text(contents)


def prepare():
    previous = next((tag for tag in git("tag", "--list", "v*", "--sort=-v:refname").splitlines()
                     if re.fullmatch(f"v{VERSION}", tag)), None)
    commits = f"{previous}..HEAD" if previous else "HEAD"
    history = git("log", "--format=%s", commits).splitlines()
    subjects = "\n".join(f"- {line}" for line in history if not re.fullmatch(f"release: v{VERSION}", line))
    if not subjects:
        return

    cargo = Path("Cargo.toml")
    package = re.search(PACKAGE_VERSION, cargo.read_text())
    if package is None or not re.fullmatch(VERSION, package["version"]):
        raise ValueError("Expected an X.Y.Z package version in Cargo.toml")
    current = package["version"]
    major, minor, patch = map(int, (previous[1:] if previous else current).split("."))
    version = f"{major}.{minor}.{patch + 1}"
    if not previous and f"release: v{current}" in history:
        version = current
    set_version(cargo, PACKAGE_VERSION, version)
    set_version(Path("Cargo.lock"), LOCK_VERSION, version)

    DIST.mkdir(exist_ok=True)
    (DIST / "notes.md").write_text(
        f"## What changed\n\n{subjects}\n\n## Install\n\n"
        "On Apple Silicon, in a terminal:\n\n"
        "```sh\ncurl -fsSL https://github.com/chewton2k/leo-code/releases/latest/download/install.sh | sh\n```\n\n"
        "Or download the archive below, extract it and move `Leo Code.app` to `/Applications`.\n"
    )
    print(version)


def manifest(version, asset, signature):
    raw_signature = signature.read_bytes()
    if len(raw_signature) != 64:
        raise ValueError("Expected a 64-byte Ed25519 signature")
    payload = DIST / asset
    if payload.stat().st_size > 64 * 1024 * 1024:
        raise ValueError("Update archive exceeds the updater's 64 MiB limit")
    with payload.open("rb") as archive:
        sha256 = hashlib.file_digest(archive, "sha256").hexdigest()
    data = {
        "version": version,
        "notes": (DIST / "notes.md").read_text()[:8192],
        "url": f"https://github.com/chewton2k/leo-code/releases/download/v{version}/{asset}",
        "signature": base64.b64encode(raw_signature).decode("ascii"),
        "sha256": sha256,
    }
    (DIST / "latest.json").write_text(json.dumps(data, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("prepare")
    write_manifest = commands.add_parser("manifest")
    write_manifest.add_argument("version")
    write_manifest.add_argument("asset")
    write_manifest.add_argument("signature", type=Path)
    args = parser.parse_args()
    if args.command == "prepare":
        prepare()
    else:
        manifest(args.version, args.asset, args.signature)
