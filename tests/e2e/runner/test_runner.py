import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
E2E_RUNNER = ROOT / "tests/e2e/run.sh"
LANGUAGE_RUNNER = ROOT / "tests/e2e/linux-language/run.sh"
RELEASE = ROOT / "tests/e2e/linux-language/release.sh"
AUDIO_TOOLS = ("dbus-run-session", "pipewire", "pipewire-pulse", "wireplumber", "pactl", "parec")


class RunnerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="al-runner-")
        self.addCleanup(self.temp.cleanup)
        self.tmp = Path(self.temp.name)
        self.suites = self.tmp / "suites"
        self.language = self.suites / "linux-language"
        self.language.mkdir(parents=True)
        shutil.copyfile(LANGUAGE_RUNNER, self.language / "run.sh")
        self.script("a-first.sh", "echo 'skipped: alpha unavailable' >&2\necho 'cleanup after skip' >&2\nexit 77\n")
        self.script("b-pass.sh", "echo 'SKIP unrelated output'\necho 'PASS middle'\n")
        self.script("c-second.sh", "echo 'beta unavailable'\nexit 77\n")
        self.script("d-pass.sh", "echo 'PASS last'\n")

    def script(self, name, body):
        (self.language / name).write_text(body)

    def run_script(self, script, **env):
        return subprocess.run(
            ["sh", str(script)], text=True, capture_output=True, timeout=15,
            env={**os.environ, "AGENTLANG": "/bin/true", "E2E_SUITES_DIR": str(self.suites), **env},
        )

    def test_multiple_skips_are_named_after_later_passes(self):
        direct = self.run_script(self.language / "run.sh")
        self.assertEqual(direct.returncode, 77, direct.stdout + direct.stderr)
        self.assertIn("SKIP a-first.sh (skipped: alpha unavailable)", direct.stdout)
        self.assertIn("SKIP c-second.sh (beta unavailable)", direct.stdout)

        other = self.suites / "other"
        other.mkdir()
        (other / "run.sh").write_text("echo 'skipped: independent' >&2\nexit 77\n")
        overall = self.run_script(E2E_RUNNER)
        self.assertEqual(overall.returncode, 0, overall.stdout + overall.stderr)
        self.assertIn("SKIP linux-language/a-first.sh (skipped: alpha unavailable)", overall.stdout)
        self.assertIn("SKIP linux-language/c-second.sh (beta unavailable)", overall.stdout)
        self.assertNotIn("SKIP linux-language/unrelated output", overall.stdout)
        self.assertIn("SKIP other (skipped: independent)", overall.stdout)
        self.assertIn("0 passed, 0 failed, 2 skipped", overall.stdout)

    def test_passing_scripts_still_pass(self):
        self.script("a-first.sh", "echo 'PASS first'\n")
        self.script("c-second.sh", "echo 'PASS second'\n")
        direct = self.run_script(self.language / "run.sh")
        self.assertEqual(direct.returncode, 0, direct.stdout + direct.stderr)
        overall = self.run_script(E2E_RUNNER)
        self.assertEqual(overall.returncode, 0, overall.stdout + overall.stderr)
        self.assertIn("PASS linux-language", overall.stdout)
        self.assertIn("1 passed, 0 failed, 0 skipped", overall.stdout)

    def test_failure_wins_over_skips_and_keeps_diagnostics(self):
        self.script("b-pass.sh", "echo 'failed test' >&2\nexit 1\n")
        direct = self.run_script(self.language / "run.sh")
        self.assertEqual(direct.returncode, 1, direct.stdout + direct.stderr)
        overall = self.run_script(E2E_RUNNER)
        self.assertEqual(overall.returncode, 1, overall.stdout + overall.stderr)
        self.assertIn("FAIL linux-language (exit 1)", overall.stdout)
        self.assertIn("SKIP a-first.sh (skipped: alpha unavailable)", overall.stdout)
        self.assertIn("SKIP c-second.sh (beta unavailable)", overall.stdout)

    def test_release_preflight_reports_each_missing_audio_tool_before_other_gates(self):
        tools = self.tmp / "tools"
        tools.mkdir()
        for name in ("sh", "dirname", "mkdir", "flock", "rm", "mktemp", "date", "git",
                     "python3", "grep", "head", "tail", "sed"):
            executable = shutil.which(name)
            self.assertIsNotNone(executable, name)
            (tools / name).symlink_to(executable)
        stub = tools / "stub"
        stub.write_text("#!/bin/sh\nexit 0\n")
        stub.chmod(0o755)
        for name in ("cargo", "rustc", "cc", "make", "objdump", "pkg-config", "Xvfb",
                     "sha256sum", "timeout", *AUDIO_TOOLS):
            (tools / name).symlink_to(stub)
        for name, body in {
            "uname": "case $1 in -s) echo Linux;; -m) echo x86_64;; esac",
            "id": "echo 1000",
            "ldd": "echo 'ldd (GNU libc) 2.0'",
        }.items():
            path = tools / name
            path.write_text("#!/bin/sh\n" + body + "\n")
            path.chmod(0o755)

        env = os.environ.copy()
        env.pop("AGENTLANG_RELEASE_ACTIVE", None)
        env["PATH"] = str(tools)
        for missing in AUDIO_TOOLS:
            with self.subTest(missing=missing):
                (tools / missing).unlink()
                out = self.tmp / ("release-" + missing)
                result = subprocess.run(
                    ["sh", str(RELEASE)], text=True, capture_output=True, timeout=15,
                    env={**env, "AGENTLANG_RELEASE_OUT": str(out)},
                )
                (tools / missing).symlink_to(stub)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                record = json.loads(result.stdout)
                self.assertEqual(record["failed"], ["preflight"])
                self.assertEqual([gate["gate"] for gate in record["gates"]], ["preflight"])
                log = (out / "logs/preflight.log").read_text()
                self.assertIn("missing prerequisite: command -v " + missing, log)
                self.assertEqual(log.count("missing prerequisite:"), 1, log)


if __name__ == "__main__":
    unittest.main()
