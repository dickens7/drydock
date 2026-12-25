import hashlib
from pathlib import Path
import plistlib
import tempfile
import unittest
import zipfile

from release import PACKAGES, ROOT, WINDOWS_BINARIES, installer_version, verify


class ReleaseTests(unittest.TestCase):
    def test_version_is_shared_and_msi_compatible(self):
        self.assertEqual(installer_version("", "0.1.0"), "0.1.0")
        self.assertEqual(installer_version("v1.4.2-rc.1", "0.1.0"), "1.4.2")
        self.assertEqual(installer_version("v2.0.3", "0.1.0"), "2.0.3")
        with self.assertRaises(ValueError):
            installer_version("v2.0.65536", "0.1.0")

    def test_macos_plist_matches_app_and_discovery(self):
        with (ROOT / "packaging/macos/Info.plist").open("rb") as stream:
            info = plistlib.load(stream)
        self.assertEqual(info["CFBundleExecutable"], "Drydock")
        self.assertIn("_freesync._tcp", info["NSBonjourServices"])

    def build_set(self, directory, extra=()):
        for stem, formats in PACKAGES.items():
            hashes = []
            for extension in formats:
                file = directory / f"{stem}.{extension}"
                if extension == "zip":
                    with zipfile.ZipFile(file, "w") as archive:
                        for name in (*WINDOWS_BINARIES, "LICENSE", "LICENSE-FreeSync.txt",
                                     "FREESYNC.md", "README.md", *extra):
                            archive.writestr(name, name)
                else:
                    file.write_text(file.name, encoding="ascii")
                hashes.append(f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}")
            (directory / f"{stem}.sha256").write_bytes("\r\n".join(hashes).encode("ascii"))

    def test_complete_release_preserves_windows_checksums(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            self.build_set(path)
            sums = verify(path)
            self.assertEqual(len(sums.splitlines()), 10)
            self.assertIn(hashlib.sha256(b"freesyncd.exe").hexdigest() + "  freesyncd.exe", sums)

    def test_incomplete_corrupt_or_mislabeled_builds_block_publication(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            self.build_set(path)
            (path / "drydock-macos-arm64.dmg").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
                verify(path)
            self.build_set(path)
            (path / "drydock-macos-x86_64.sha256").write_bytes(b"")
            with self.assertRaisesRegex(ValueError, "Missing checksums"):
                verify(path)
            self.build_set(path, ("portable.txt",))
            with self.assertRaisesRegex(ValueError, "ZIP contents"):
                verify(path)
            self.assertFalse((path / "SHA256SUMS.txt").exists())
