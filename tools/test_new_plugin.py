"""Exercise the CLI against private copies of the in-repository starter."""
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class NewPluginTest(unittest.TestCase):
    def setUp(self):
        scratch = ROOT / "target" / "night" / "sdk-check"
        scratch.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=scratch)
        self.addCleanup(temp.cleanup)
        self.workspace = Path(temp.name)
        self.tools = self.workspace / "tools"
        self.template = self.tools / "plugin-template"
        (self.template / "src").mkdir(parents=True)
        (self.template / "ci").mkdir()
        for file in ("Cargo.toml", "plugin.toml", "src/lib.rs", "package.py", "pack.py", "ci/plugin.yml"):
            shutil.copyfile(ROOT / "tools/plugin-template" / file, self.template / file)
        shutil.copyfile(ROOT / "tools/new-plugin.py", self.tools / "new-plugin.py")
        for file in ("Cargo.lock", "Cargo.toml"):
            shutil.copyfile(ROOT / file, self.workspace / file)

    def cli(self, *args, success=True):
        result = subprocess.run([sys.executable, self.tools / "new-plugin.py", *args],
                                cwd=self.workspace, capture_output=True)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_metadata_and_only_starter_sources(self):
        (self.template / "config.toml").write_text("local-only", encoding="utf-8")
        (self.template / "target").mkdir()
        (self.template / "target/leftover").touch()
        before = (self.workspace / "Cargo.lock").read_bytes()
        name = '竹林 "hello_plugin" \\ Greeter'
        author = 'A & B # "Team"'
        self.cli("our_greeter", "--name", name, "--author", author)
        project = self.tools / "our-greeter"
        self.assertEqual({p.relative_to(project).as_posix() for p in project.rglob("*") if p.is_file()},
                         {"Cargo.toml", "plugin.toml", "src/lib.rs", "package.py"})
        info = tomllib.loads((project / "plugin.toml").read_text(encoding="utf-8"))
        cargo = tomllib.loads((project / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(info["id"], "our_greeter")
        self.assertEqual(info["name"], name)
        self.assertEqual(info["authors"], [author])
        self.assertEqual(info["version"], cargo["package"]["version"])
        self.assertEqual(cargo["package"]["name"], "our-greeter")
        self.assertEqual(cargo["lib"]["name"], info["id"])
        self.assertEqual(cargo["dependencies"]["bamboo-plugin"]["path"], "../../crates/bamboo-plugin")
        self.assertEqual((project / "src/lib.rs").read_bytes(), (self.template / "src/lib.rs").read_bytes())
        self.assertEqual((project / "package.py").read_bytes(), (self.template / "package.py").read_bytes())
        self.assertEqual((self.workspace / "Cargo.lock").read_bytes(), before)

    def test_no_clobber_or_conflicting_names(self):
        self.cli("first_greeter")
        project = self.tools / "first-greeter"
        self.assertIn('name = "First Greeter"', (project / "plugin.toml").read_text(encoding="utf-8"))
        local = project / "src/lib.rs"
        local.write_bytes(b"local changes")
        self.cli("first_greeter", success=False)
        self.assertEqual(local.read_bytes(), b"local changes")
        project.rename(self.tools / "moved")
        self.cli("first_greeter", success=False)
        self.cli("next_plugin", "--name", "FIRST GREETER", success=False)
        self.assertFalse((self.tools / "next-plugin").exists())
        (self.tools / "taken").touch()
        self.cli("taken", success=False)
        self.assertTrue((self.tools / "taken").is_file())

    def test_bad_names_and_paths_leave_no_project(self):
        for key in ("../outside", "..\\outside", "other/folder", "D:other", "1name", "_", "a__b",
                    "Upper", "hy-phen", "a_", "x" * 65, "async", "gen", "con", "lpt1",
                    "hello_plugin", "bamboo_plugin", "bamboo_lands"):
            with self.subTest(key=key):
                self.cli(key, success=False)
        for field in ("--name", "--author"):
            for bad in ("", "  ", "a\nb", "x" * 129):
                self.cli("valid_id", field, bad, success=False)
        self.assertFalse((self.workspace / "outside").exists())
        self.assertEqual({p.name for p in self.tools.iterdir()}, {"new-plugin.py", "plugin-template"})

    def test_a_project_of_its_own_builds_against_a_pinned_release(self):
        version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
        project = self.workspace / "somewhere/else"
        self.cli("our_greeter", "--dir", project, "--name", "我们的", "--author", "Alex")
        self.assertEqual({p.relative_to(project).as_posix() for p in project.rglob("*") if p.is_file()},
                         {"Cargo.toml", "plugin.toml", "src/lib.rs", "package.py", "pack.py", ".gitignore",
                          ".github/workflows/plugin.yml"})
        cargo = tomllib.loads((project / "Cargo.toml").read_text(encoding="utf-8"))
        source = {"git": "https://github.com/WJZ-P/Bamboo", "tag": "v" + version}
        self.assertEqual(cargo["dependencies"]["bamboo-plugin"], source)
        self.assertEqual(cargo["dev-dependencies"]["bamboo-plugin-test"], source)
        self.assertEqual(cargo["lib"]["name"], "our_greeter")
        self.assertTrue(cargo["profile"]["release"]["strip"])
        self.assertEqual(cargo["workspace"], {})
        self.assertEqual(tomllib.loads((project / "plugin.toml").read_text(encoding="utf-8"))["name"], "我们的")
        self.assertEqual({p.name for p in self.tools.iterdir()}, {"new-plugin.py", "plugin-template"})

        # Other sources, and directories that already hold something.
        other = self.workspace / "other"
        other.mkdir()
        self.cli("other_one", "--dir", other, "--git", "file:///bamboo", "--rev", "abc123")
        cargo = tomllib.loads((other / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(cargo["dependencies"]["bamboo-plugin"], {"git": "file:///bamboo", "rev": "abc123"})
        self.cli("other_one", "--dir", other, success=False)
        self.cli("other_one", "--tag", "v1", success=False)
        self.cli("serde", "--dir", self.workspace / "taken", success=False)
        self.cli("Bad-Name", "--dir", self.workspace / "taken", success=False)
        self.assertFalse((self.workspace / "taken").exists())

    def test_a_checkout_between_releases_is_pinned_to_its_commit(self):
        def git(*args):
            identity = ("-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false")
            return subprocess.run(["git", *identity, *args], cwd=self.workspace, check=True,
                                  capture_output=True, text=True).stdout.strip()

        git("init", "-q")
        git("add", "Cargo.toml")
        git("commit", "-qm", "start")

        def source(name):
            self.cli(name, "--dir", self.workspace / name)
            cargo = (self.workspace / name / "Cargo.toml").read_text(encoding="utf-8")
            return tomllib.loads(cargo)["dependencies"]["bamboo-plugin"]

        self.assertEqual(source("first_one")["rev"], git("rev-parse", "HEAD"))
        version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
        git("tag", "v" + version)
        self.assertEqual(source("second_one")["tag"], "v" + version)


if __name__ == "__main__":
    unittest.main()
