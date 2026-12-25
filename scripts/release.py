"""Shared installer version and integrity checks for a desktop release."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
PACKAGES = {
    "drydock-windows-x86_64": ("msi", "zip"),
    "drydock-macos-arm64": ("pkg", "dmg"),
    "drydock-macos-x86_64": ("pkg", "dmg"),
}
WINDOWS_BINARIES = ("drydock.exe", "drydock-helper.exe", "drydock-pack.exe", "freesyncd.exe")


def installer_version(tag, workspace):
    match = re.fullmatch(r"v([0-9]+\.[0-9]+\.[0-9]+)(?:[-+].+)?", tag)
    value = match.group(1) if match else workspace
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", value):
        raise ValueError(f"Invalid installer version {value!r}")
    parts = tuple(map(int, value.split(".")))
    if any(number > limit for number, limit in zip(parts, (255, 255, 65535))):
        raise ValueError(f"Version {value} exceeds the MSI version range")
    return ".".join(map(str, parts))


def verify(directory):
    """Require the complete package set and verify each builder's own hashes."""
    sums = {}
    for stem, extensions in PACKAGES.items():
        expected = {f"{stem}.{ext}" for ext in extensions}
        manifest = directory / f"{stem}.sha256"
        for line in manifest.read_text(encoding="ascii").splitlines():
            digest, separator, name = line.partition("  ")
            if not separator or name not in expected:
                raise ValueError(f"Unexpected or duplicate file in {manifest.name}")
            expected.remove(name)
            file = directory / name
            if not file.stat().st_size:
                raise ValueError(f"Empty package {name}")
            with file.open("rb") as stream:
                actual = hashlib.file_digest(stream, "sha256").hexdigest()
            if actual != digest:
                raise ValueError(f"Checksum mismatch for {name}")
            sums[name] = actual
        if expected:
            raise ValueError(f"Missing checksums for {sorted(expected)}")

    # Retain the individual executable hashes consumed by earlier Windows builds.
    with zipfile.ZipFile(directory / "drydock-windows-x86_64.zip") as archive:
        names = archive.namelist()
        required = {*WINDOWS_BINARIES, "LICENSE", "LICENSE-FreeSync.txt", "FREESYNC.md", "README.md"}
        if set(names) != required or len(names) != len(required):
            raise ValueError("Unexpected Windows portable ZIP contents")
        for name in WINDOWS_BINARIES:
            with archive.open(name) as stream:
                sums[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    result = "".join(f"{sums[name]}  {name}\n" for name in sorted(sums))
    (directory / "SHA256SUMS.txt").write_text(result, encoding="ascii")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("version")
    commands.add_parser("verify").add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.command == "version":
        with (ROOT / "Cargo.toml").open("rb") as manifest:
            version = tomllib.load(manifest)["workspace"]["package"]["version"]
        tag = os.environ.get("GITHUB_REF_NAME", "") if os.environ.get("GITHUB_REF_TYPE") == "tag" else ""
        print(installer_version(tag, version))
    else:
        print(verify(args.directory), end="")


if __name__ == "__main__":
    main()
