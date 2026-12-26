"""Test local package selection without a live user service manager."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

INSTALLER = Path(__file__).resolve().parents[2] / "scripts/install-local.sh"


class Install(unittest.TestCase):
    def test_select_service(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp) / "test home"
            config = home / "config"
            tools = Path(tmp) / "tools"
            tools.mkdir()
            fake = tools / "systemctl"
            fake.write_text('#!/bin/sh\necho "$@" >> "$HOME/commands"\n')
            fake.chmod(0o755)
            env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(config),
                       PATH=f"{tools}:/usr/bin:/bin")
            app = tools / "desktop app"
            daemon = tools / "background"
            app.write_text("window")
            daemon.write_text("service")
            bin_dir = home / ".local/bin"
            unit = config / "systemd/user/internet-swap.service"
            launcher = home / ".local/share/applications/internet-swap.desktop"

            def run(*args, expected=0):
                proc = subprocess.run([INSTALLER, *args], env=env, capture_output=True)
                self.assertEqual(proc.returncode, expected, proc.stderr)

            run(expected=2)
            run(app, tools / "missing", expected=2)
            self.assertFalse(unit.exists())
            run(app)
            original = unit.read_bytes()
            self.assertIn(b"internet-swap.AppImage --daemon", original)
            desktop = launcher.read_bytes()
            self.assertIn(b"internet-swap.AppImage", desktop)
            run(app, daemon)
            self.assertIn(b"internet-swap-daemon --daemon", unit.read_bytes())
            self.assertEqual(launcher.read_bytes(), desktop)
            executable = bin_dir / "internet-swap-daemon"
            self.assertTrue(os.access(executable, os.X_OK))
            self.assertEqual(executable.read_text(), "service")
            run(bin_dir / "internet-swap.AppImage", executable)
            self.assertEqual(executable.read_text(), "service")
            run(app)
            self.assertEqual(unit.read_bytes(), original)
            self.assertEqual((home / "commands").read_text().splitlines(),
                             ["--user daemon-reload", "--user start internet-swap.service"] * 4)


if __name__ == "__main__":
    unittest.main()
