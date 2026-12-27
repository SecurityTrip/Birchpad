"""Check the Linux application graph and the shared lockfile (ADR 0002)."""

import subprocess
import tomllib
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class LinuxDesktop(unittest.TestCase):
    def test_lockfile_has_one_fixed_zbus_even_for_inactive_backends(self):
        with (ROOT / "Cargo.lock").open("rb") as lock:
            packages = tomllib.load(lock)["package"]
        versions = [p["version"] for p in packages if p["name"] == "zbus"]
        self.assertEqual(len(versions), 1, versions)
        self.assertRegex(versions[0], r"^\d+\.\d+\.\d+$")
        self.assertGreaterEqual(tuple(map(int, versions[0].split("."))), (6, 9, 0))

    def test_application_keeps_linux_desktop_features_without_dev_dependencies(self):
        tree = subprocess.check_output(
            [
                "cargo", "tree", "--locked", "--target", "x86_64-unknown-linux-gnu",
                "-p", "birchpad", "--edges", "normal,build", "--prefix", "none",
                "--format", "{p}|{f}",
            ],
            cwd=ROOT,
            encoding="utf-8",
        )
        features = {}
        for line in tree.splitlines():
            package, _, enabled = line.partition("|")
            features[package.split()[0]] = set(enabled.removesuffix(" (*)").split(","))
        self.assertNotIn("gpui-pre", features["gpui-kit"])
        self.assertTrue({"x11", "wayland"} <= features["gpui-fast-linux"])
        self.assertTrue({"file_chooser", "open_uri", "settings"} <= features["ashpd"])
        self.assertIn("zbus", features["notify-rust"])
        self.assertIn("nexaccess-unix", features)
        self.assertIn("nexaccess-atspi-proxies", features)
        self.assertIn("oo7", features)
        self.assertIn("zbus", features)
