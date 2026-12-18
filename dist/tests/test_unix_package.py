#!/usr/bin/env python3
"""Exercise the test-package command with a real native executable."""
import hashlib
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
PACK = ROOT / "dist/unix/package.sh"
REVISION = "0123456789abcdef0123456789abcdef01234567"


class UnixPackageTest(unittest.TestCase):
    def test_archive_contains_executable_and_notices_with_verified_checksum(self):
        platform = {("Linux", "x86_64"): "linux-x86_64", ("Darwin", "x86_64"): "macos-x86_64", ("Darwin", "arm64"): "macos-aarch64"}.get((os.uname().sysname, os.uname().machine))
        if platform is None:
            self.skipTest("unsupported test host")
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            fixture = out / "fixture"
            subprocess.run(["cc", "-x", "c", "-o", str(fixture), "-"], input="int main(void) { return 0; }\n", text=True, check=True)
            subprocess.run([str(PACK), str(fixture), platform, REVISION, str(out)], check=True)
            archive = out / f"asciimural-{platform}-{REVISION}.tar.gz"
            checksum = (out / "SHA256SUMS").read_text().strip()
            self.assertEqual(checksum, f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}")
            with tarfile.open(archive) as tar:
                tar.extractall(out / "extracted", filter="data")
            package = out / "extracted" / f"asciimural-{platform}-{REVISION}"
            self.assertTrue(os.access(package / "asciimural", os.X_OK))
            subprocess.run([str(package / "asciimural")], check=True)
            self.assertEqual((package / "REVISION").read_text().strip(), REVISION)
            for name in ("LICENSE", "Inter-OFL.txt", "JetBrainsMono-OFL.txt"):
                self.assertTrue((package / name).is_file(), name)

    def test_rejects_binary_for_wrong_architecture(self):
        if os.uname().sysname != "Linux" or os.uname().machine != "x86_64":
            self.skipTest("fixture is Linux x86_64")
        with tempfile.TemporaryDirectory() as tmp:
            result = subprocess.run([str(PACK), "/usr/bin/true", "macos-aarch64", REVISION, tmp], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(list(Path(tmp).glob("*.tar.gz")))


if __name__ == "__main__":
    unittest.main()
