"""Exercise the release path with disposable files and a simulated GitHub API."""

import hashlib
import io
import json
import os
import plistlib
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import release
import release_toolchains
import jffi

SHA = "1234567890abcdef" * 2 + "12345678"
MAIN = "refs/heads/main"
PUSH = {"after": SHA, "deleted": False}
MANUAL = {"inputs": {"mode": "draft"}}
TAG = "v1.2.3-b42.g1234567890ab"


class Eligibility(unittest.TestCase):
    def test_workflow_only_packages_and_limits_signing_secrets_to_native_steps(self):
        workflows = release.ROOT / ".github/workflows"
        self.assertFalse((workflows / "ci.yml").exists())
        workflow = (workflows / "release.yml").read_text("utf-8")
        self.assertIn("branches: [main, master]", workflow)
        self.assertNotRegex(workflow, r"pull_request|unittest|jffi\.py (?:test|check)|(?:zig|cargo) test")
        self.assertEqual(workflow.count("contents: write"), 1)
        for system, keys in (("Windows", release.signing.WINDOWS),
                             ("macOS", release.signing.MAC + release.signing.NOTARY)):
            step = workflow.split(f"if: runner.os == '{system}'", 1)[1].split("\n      - ", 1)[0]
            self.assertIn("python -I scripts/release.py package", step)
            for key in keys:
                self.assertIn(f"secrets.{key}", step)
                self.assertEqual(workflow.count(f"secrets.{key}"), 1)

    def test_beta_cannot_be_promoted_by_a_manual_retry(self):
        manual = {"inputs": {"mode": "package", "beta": "true"}}
        self.assertEqual(release.release_channel("workflow_dispatch", manual, ""), "beta")
        self.assertEqual(release.release_channel("workflow_dispatch", MANUAL, "[Beta]"), "beta")
        self.assertEqual(release.release_channel("push", manual, ""), "stable")
        self.assertEqual(release.release_channel("push", PUSH, "Release\n[beta]"), "beta")
        self.assertEqual(release.release_mode("push", MAIN, PUSH, SHA, "[beta] [skip release]"), "skip")
        self.assertEqual(release.release_mode("push", MAIN, PUSH, SHA, "[beta] [package only]"), "package")

    def test_only_exact_release_branches_and_explicit_events(self):
        for ref in (MAIN, "refs/heads/master"):
            self.assertEqual(release.release_mode("push", ref, PUSH, SHA, "Fix [skip tests]"), "draft")
            self.assertEqual(release.release_mode("workflow_dispatch", ref, MANUAL, SHA, "Retry"), "draft")
        for ref in ("refs/heads/Main", "refs/heads/main/foo", "refs/heads/topic", "refs/tags/main", "main"):
            with self.subTest(ref=ref):
                self.assertEqual(release.release_mode("push", ref, PUSH, SHA, ""), "skip")
                self.assertEqual(release.release_mode("workflow_dispatch", ref, MANUAL, SHA, ""), "skip")
        for event in ("pull_request", "pull_request_target", "workflow_run", "schedule"):
            self.assertEqual(release.release_mode(event, MAIN, PUSH, SHA, ""), "skip")

    def test_skipped_deletions_and_inconsistent_pushes_are_ineligible(self):
        for payload in ({}, {"inputs": {}}, {"inputs": {"mode": "checks"}}, {"inputs": {"mode": "unknown"}}):
            self.assertEqual(release.release_mode("workflow_dispatch", MAIN, payload, SHA, ""), "skip")
        for payload in ({}, dict(PUSH, deleted=True), dict(PUSH, after="a" * 40)):
            self.assertEqual(release.release_mode("push", MAIN, payload, SHA, ""), "skip")

    def test_flags_in_head_subject_or_body_apply_to_manual_and_automatic_drafts(self):
        for message in ("[SKIP Release] Fix", "Merge\n\nDetails [No ReLeAsE]\n", "Fix [skip release]"):
            self.assertEqual(release.release_mode("push", MAIN, PUSH, SHA, message), "skip")
            self.assertEqual(release.release_mode("workflow_dispatch", MAIN, MANUAL, SHA, message), "skip")
        payload = dict(PUSH, commits=[{"message": "[skip release]"}, {"message": "Update"}])
        self.assertEqual(release.release_mode("push", MAIN, payload, SHA, "Update"), "draft")
        self.assertEqual(release.release_mode("push", MAIN, PUSH, SHA, "Document how to skip release"), "draft")

    def test_package_rehearsals_can_only_reduce_release_permissions(self):
        manual = {"inputs": {"mode": "package"}}
        for event, payload in (("push", PUSH), ("workflow_dispatch", MANUAL), ("workflow_dispatch", manual)):
            self.assertEqual(release.release_mode(event, MAIN, payload, SHA, "[Package Only]"), "package")
            self.assertEqual(release.release_mode(event, MAIN, payload, SHA, "[package only] [skip release]"), "skip")
            self.assertEqual(release.release_mode(event, "refs/heads/test", payload, SHA, "[package only]"), "skip")
        self.assertEqual(release.release_mode("workflow_dispatch", MAIN, manual, SHA, ""), "package")
        self.assertEqual(release.release_mode("workflow_dispatch", MAIN, {}, SHA, "[package only]"), "skip")
        self.assertEqual(release.release_mode("pull_request", MAIN, PUSH, SHA, "[package only]"), "skip")

    def test_rehearsal_checks_every_download_and_cannot_create_a_draft(self):
        with tempfile.TemporaryDirectory() as temp:
            event = Path(temp) / "event.json"
            event.write_text(json.dumps(PUSH), encoding="utf-8")
            env = dict(GITHUB_EVENT_PATH=str(event), GITHUB_EVENT_NAME="push", GITHUB_REF=MAIN,
                       RUNNER_TEMP=temp, GITHUB_SHA=SHA)
            directory = Path(temp) / "packages"
            with (
                patch.dict(os.environ, env),
                patch.object(release.subprocess, "check_output", side_effect=[SHA, b"[package only]"] * 3),
                patch.object(release, "create_draft") as write,
                patch.object(release, "release_tag", return_value=TAG),
                patch.object(release, "package") as package,
                patch.object(sys, "argv", ["release.py", "package"]),
            ):
                release.main()
                package.assert_called_once_with(directory, TAG)
                for target in release.TARGETS:
                    dest = release.package_path(directory, TAG, target)
                    dest.parent.mkdir(parents=True)
                    dest.write_bytes(b"fixture")
                sys.argv[1] = "verify"
                release.main()
                self.assertEqual(len((directory / release.CHECKSUMS).read_text().splitlines()), 3)
                sys.argv[1] = "draft"
                with self.assertRaisesRegex(RuntimeError, "ineligible"):
                    release.main()
                write.assert_not_called()

    def test_plan_emits_only_a_fixed_mode_and_ineligible_commands_cannot_write(self):
        with tempfile.TemporaryDirectory() as temp:
            event = Path(temp) / "event.json"
            event.write_text(json.dumps(PUSH), encoding="utf-8")
            output = Path(temp) / "output"
            env = dict(GITHUB_EVENT_PATH=str(event), GITHUB_EVENT_NAME="push", GITHUB_REF=MAIN,
                       GITHUB_OUTPUT=str(output), GITHUB_SHA=SHA)
            with (
                patch.dict(os.environ, env),
                patch.object(release.subprocess, "check_output",
                             side_effect=[SHA, b"Fix\n[no release]\nmode=draft"] * 5 + ["b" * 40]),
                patch.object(release, "create_draft") as write,
                patch.object(release, "package") as package,
                patch.object(sys, "argv", ["release.py", "plan"]),
            ):
                release.main()
                self.assertEqual(output.read_text(), "mode=skip\nchannel=stable\ndelivery=\n")
                for command in ("package", "source", "verify", "draft"):
                    sys.argv[1] = command
                    with self.assertRaisesRegex(RuntimeError, "ineligible"):
                        release.main()
                with self.assertRaisesRegex(RuntimeError, "checkout"):
                    release.main()
                write.assert_not_called()
                package.assert_not_called()


class Workspace(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.build = self.root / "gpui/target/release"
        self.build.mkdir(parents=True)
        self.enterContext(patch.multiple(release, ROOT=self.root, BUILD=self.build))
        self.enterContext(patch.dict(os.environ, {
            name: "" for name in (*release.signing.WINDOWS, *release.signing.MAC, *release.signing.NOTARY,
                                 "JFFI_REQUIRE_SIGNING", "GITHUB_STEP_SUMMARY")
        }))


class Packaging(Workspace):
    def setUp(self):
        super().setUp()
        for path in release.notices():
            path.write_bytes(path.name.encode())

    def test_tags_match_the_app_and_are_stable_across_reruns(self):
        self.enterContext(patch.object(release.versioning, "current", return_value=("1.2.3", 42)))
        self.assertEqual(release.release_tag(SHA), TAG)
        self.assertEqual(release.release_tag("e" * 64), "v1.2.3-b42.geeeeeeeeeeee")
        self.assertEqual(release.release_tag(SHA, True), "v1.2.3beta-b42.g1234567890ab")
        self.assertNotEqual(release.release_tag("a" * 40), TAG)
        for invalid in ("main", SHA[:12], SHA + "0", "b" * 63, SHA + "\n", "../evil"):
            with self.assertRaises(ValueError):
                release.release_tag(invalid)

    def test_revision_uses_checkout_or_archive_name_without_inheriting_parent_git(self):
        with patch.object(jffi, "ROOT", self.root / ("JFFI-" + TAG)), patch("subprocess.run") as run:
            self.assertEqual(jffi.build_revision(), SHA[:12])
            run.assert_not_called()
        with patch.object(jffi, "ROOT", self.root):
            self.assertEqual(jffi.build_revision(), "")
            (self.root / ".git").mkdir()
            with patch("shutil.which", return_value="git"), patch("subprocess.run") as run:
                run.return_value = subprocess.CompletedProcess([], 0, stdout=SHA + "\n")
                self.assertEqual(jffi.build_revision(), SHA[:12])
                self.assertEqual(run.call_args.kwargs["cwd"], self.root)

    def test_mac_bundle_embeds_separate_product_and_build_versions(self):
        for name in ("jffi", "jffi-engine"):
            (self.build / name).write_bytes(b"fixture")
        with patch("jffi.mac_icon"), patch("subprocess.run"), patch.dict(os.environ, JFFI_CODESIGN_IDENTITY=""):
            bundle = jffi.mac_bundle(self.build, "1.2.3", "42")
        info = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())
        self.assertEqual(info["CFBundleShortVersionString"], "1.2.3")
        self.assertEqual(info["CFBundleVersion"], "42")

    def test_portable_zip_contains_only_both_executables_and_notices(self):
        binary = b"MZ".ljust(60, b"\0") + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86"
        for name in ("jffi.exe", "jffi-engine.exe", "extra.exe", "debug.pdb"):
            (self.build / name).write_bytes(binary)
        with patch.object(sys, "platform", "win32"):
            release.package(self.root, TAG)
        path = release.package_path(self.root, TAG, "windows-x64")
        with zipfile.ZipFile(path) as archive:
            self.assertEqual(archive.namelist(), [
                "jffi.exe", "jffi-engine.exe", "LICENSE", "THIRD_PARTY_NOTICES.md", "THIRD_PARTY_NOTICES.txt"
            ])
            self.assertEqual(archive.read("jffi-engine.exe"), binary)
            self.assertEqual(archive.read("LICENSE"), b"LICENSE")
        (self.build / "jffi-engine.exe").write_bytes(binary[:-2] + b"\x64\xaa")
        with self.assertRaisesRegex(ValueError, "x64"):
            release.windows_zip(self.root / "wrong-arch.zip")

    def test_mac_image_is_built_from_a_verified_copy_with_both_notices(self):
        source = self.build / "JFFI.app/Contents"
        (source / "MacOS").mkdir(parents=True)
        (source / "Resources").mkdir()
        for name in ("jffi", "jffi-engine"):
            (source / "MacOS" / name).write_bytes(b"binary")
        destination = self.root / "package.dmg"

        def mac_installer(bundle):
            for notice in release.notices():
                self.assertEqual((bundle / "Contents/Resources" / notice.name).read_bytes(), notice.read_bytes())
            image = bundle.with_suffix(".dmg")
            image.write_bytes(b"verified image")
            return image

        with (
            patch.object(sys, "path", sys.path.copy()),
            patch("jffi.mac_installer", side_effect=mac_installer),
            patch.object(release.subprocess, "run") as run,
        ):
            release.macos_dmg(destination)
        commands = [call.args[0] for call in run.call_args_list]
        self.assertEqual([cmd[0] for cmd in commands], ["lipo", "lipo", "codesign", "codesign"])
        self.assertEqual([cmd[1].name for cmd in commands[:2]], ["jffi", "jffi-engine"])
        self.assertTrue(all(cmd[-2:] == ["-verify_arch", "arm64"] for cmd in commands[:2]))
        self.assertIn("--verify", commands[-1])
        self.assertTrue(all(call.kwargs["check"] for call in run.call_args_list))
        self.assertEqual(destination.read_bytes(), b"verified image")
        self.assertEqual(list((source / "Resources").iterdir()), [])

    def test_source_has_only_tracked_export_and_verified_offline_inputs(self):
        sqlite = Path(".deps/sqlite")
        for name in ("sqlite3.c", "sqlite3.h"):
            path = self.root / sqlite / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"fixture")

        def commands(command, **kwargs):
            self.assertTrue(kwargs["check"])
            if command[:2] == ["git", "archive"]:
                self.assertEqual(command[-1], SHA)
                with tarfile.open(command[-2], "w") as archive:
                    for name in ("LICENSE", "gpui/Cargo.lock", "jffi.py", "indexer/build.zig", "scripts/release.py"):
                        archive.add(self.root / "LICENSE", arcname=name)
            else:
                self.assertEqual(command[:2], ["cargo", "metadata"])
                self.assertIn("--offline", command)
                self.assertIn("--locked", command)
                self.assertFalse(Path(kwargs["env"]["CARGO_HOME"]).exists())
                app = kwargs["cwd"]
                self.assertEqual(app.parent.parent.name, "unpacked")
                self.assertEqual((app / "vendor/example.rs").read_text(), "fn main() {}")
                self.assertEqual((app / "vendor/report-\U0001fab2.md").read_text(), "template")

        def vendor(command, cwd):
            self.assertEqual(command, ["cargo", "vendor", "--locked", "--versioned-dirs", "vendor"])
            (cwd / "vendor").mkdir()
            (cwd / "vendor/example.rs").write_text("fn main() {}")
            (cwd / "vendor/report-\U0001fab2.md").write_text("template")
            return b'[source.vendored-sources]\ndirectory = "vendor"\n'

        with (
            patch.object(sys, "path", sys.path.copy()),
            patch("jffi.sqlite_source", return_value=sqlite),
            patch("jffi.INDEXER", self.root),
            patch("subprocess.run", side_effect=commands) as run,
            patch("subprocess.check_output", side_effect=vendor),
        ):
            release.source_package(self.root, TAG, SHA)
        self.assertEqual(run.call_count, 2)
        with tarfile.open(release.package_path(self.root, TAG, "source")) as archive:
            for name in ("LICENSE", "jffi.py", "gpui/Cargo.lock", "gpui/.cargo/config.toml",
                         "gpui/vendor/example.rs", "indexer/.deps/sqlite/sqlite3.c", "indexer/.deps/sqlite/sqlite3.h"):
                self.assertIn(f"JFFI-{TAG}/{name}", archive.getnames())
            self.assertFalse(any("target/" in path for path in archive.getnames()))

    def test_source_round_trip_rejects_replaced_filenames_and_edited_bytes(self):
        tree = self.root / "project"
        tree.mkdir()
        template = tree / "feature-\u2b50.md"
        template.write_bytes(b"sample")
        path = self.root / "source.tar.gz"
        with tarfile.open(path, "x:gz") as archive:
            archive.add(tree, arcname=tree.name)
        template.write_bytes(b"edited")
        with self.assertRaisesRegex(ValueError, "filenames or contents"):
            release.verify_source(path, tree, self.root / "changed")
        template.write_bytes(b"sample")
        template.rename(tree / "feature.md")
        with self.assertRaisesRegex(ValueError, "filenames or contents"):
            release.verify_source(path, tree, self.root / "renamed")


class Drafts(Workspace):
    def setUp(self):
        super().setUp()
        self.enterContext(patch.dict(os.environ, GITHUB_REPOSITORY="moved/project", GITHUB_ACTIONS="true",
                                     GH_TOKEN="test-only"))
        self.api = self.enterContext(patch.object(release.subprocess, "check_output"))
        self.write = self.enterContext(patch.object(release.subprocess, "run"))
        self.paths = [release.package_path(self.root, TAG, target) for target in release.TARGETS]
        for path in self.paths:
            path.parent.mkdir()
            path.write_bytes(path.name.encode())
        self.existing = {
            "tag_name": TAG, "target_commitish": SHA, "draft": True,
            "assets": [{"name": p.name, "state": "uploaded", "size": 1}
                       for p in [*self.paths, self.root / release.CHECKSUMS]],
        }

    def test_create_targets_the_tested_sha_and_includes_exact_sha256s(self):
        self.api.side_effect = ['[[]]', '[]']
        release.create_draft(self.root, TAG, SHA)
        self.write.assert_called_once()
        command = self.write.call_args.args[0]
        self.assertEqual(command[:4], ["gh", "release", "create", TAG])
        self.assertIn("--draft", command)
        self.assertEqual(command[command.index("--title") + 1], "v1.2.3:b42.g1234567890ab")
        self.assertNotIn("--clobber", command)
        self.assertEqual(command[command.index("--target") + 1], SHA)
        self.assertEqual(command[command.index("--repo") + 1], "moved/project")
        self.assertIn(f"python -I -m tarfile --filter data -e JFFI-{TAG}-source.tar.gz",
                      command[command.index("--notes") + 1])
        self.assertTrue(self.write.call_args.kwargs["check"])
        sums = self.root / release.CHECKSUMS
        self.assertEqual(command[-4:], [*self.paths, sums])
        expected = "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in self.paths)
        self.assertEqual(sums.read_bytes(), expected.encode())

    def test_existing_draft_on_second_page_is_untouched(self):
        self.api.return_value = json.dumps([[{"tag_name": "other"}], [self.existing]])
        release.create_draft(self.root, TAG, SHA)
        self.assertIn("--paginate", self.api.call_args.args[0])
        self.assertIn("--slurp", self.api.call_args.args[0])
        self.write.assert_not_called()

    def test_beta_release_is_always_a_draft_and_prerelease(self):
        self.api.side_effect = ['[[]]', '[]']
        beta_tag = TAG.replace("-b42", "beta-b42")
        for target in release.TARGETS:
            release.package_path(self.root, TAG, target).rename(release.package_path(self.root, beta_tag, target))
        release.create_draft(self.root, beta_tag, SHA, beta=True)
        command = self.write.call_args.args[0]
        self.assertIn("--draft", command)
        self.assertIn("--prerelease", command)
        self.assertEqual(command[command.index("--title") + 1], "v1.2.3beta:b42.g1234567890ab")

    def test_published_release_is_untouched(self):
        self.api.return_value = json.dumps([[dict(self.existing, draft=False, assets=[])]])
        release.create_draft(self.root, TAG, SHA)
        self.write.assert_not_called()

    def test_preexisting_tag_conflict_incomplete_draft_and_api_failure_block_creation(self):
        for responses in (
            [json.dumps([[dict(self.existing, prerelease=True)]])],
            ["[[]]", json.dumps([{"ref": f"refs/tags/{TAG}"}])],
            [json.dumps([[dict(self.existing, target_commitish="b" * 40)]])],
            [json.dumps([[dict(self.existing, assets=[])]])],
            [json.dumps([[self.existing, self.existing]])],
            [subprocess.CalledProcessError(1, ["gh", "api"])],
        ):
            with self.subTest(responses=responses):
                self.api.side_effect = responses
                with self.assertRaises((RuntimeError, subprocess.CalledProcessError)):
                    release.create_draft(self.root, TAG, SHA)
                self.write.assert_not_called()
                (self.root / release.CHECKSUMS).unlink()

    def test_invalid_packages_or_missing_token_block_api_access(self):
        with patch.dict(os.environ, GH_TOKEN=""):
            with self.assertRaises(RuntimeError):
                release.create_draft(self.root, TAG, SHA)
        self.paths[0].write_bytes(b"")
        with self.assertRaises(ValueError):
            release.create_draft(self.root, TAG, SHA)
        self.api.assert_not_called()
        self.write.assert_not_called()

    def test_stray_files_and_missing_platforms_do_not_reach_github(self):
        extra = self.paths[0].parent / "other.zip"
        extra.write_bytes(b"unexpected")
        for missing in (False, True):
            if missing:
                extra.unlink()
                self.paths[1].unlink()
            with self.assertRaises(ValueError):
                release.create_draft(self.root, TAG, SHA)
            (self.root / release.CHECKSUMS).unlink()
        self.api.assert_not_called()
        self.write.assert_not_called()


class Toolchains(Workspace):
    def test_toolchain_selection_and_temporary_path_on_each_runner(self):
        app = self.root / "gpui"
        (app / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.2.3"')
        output = self.root / "path"
        env = dict(RUNNER_TEMP=str(self.root), GITHUB_PATH=str(output), RUSTUP_TOOLCHAIN="nightly")
        for (system, arch), (host, filename, checksum) in release_toolchains.HOSTS.items():
            with (
                self.subTest(host=host),
                patch.object(sys, "platform", system),
                patch("platform.machine", return_value=arch.upper()),
                patch.dict(os.environ, env),
                patch.object(release_toolchains, "APP", app),
                patch.object(release_toolchains, "install_zig", return_value=self.root / "zig") as install,
                patch("subprocess.run") as run,
                patch("subprocess.check_output", return_value=f"host: {host}\nrelease: 1.2.3\n") as rustc,
            ):
                release_toolchains.main()
                self.assertNotIn("RUSTUP_TOOLCHAIN", os.environ)
                self.assertEqual(run.call_args.kwargs["cwd"], app)
                rustc.assert_called_once_with(["rustc", "-vV"], cwd=app, text=True)
                self.assertEqual(install.call_args.args[1:], (filename, checksum))
                self.assertEqual(output.read_text().strip(), str(self.root / "zig"))
                output.unlink()

    def test_archive_version_must_match_before_zig_is_exposed(self):
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as archive:
            archive.writestr("zig/zig.exe", b"fixture")
        digest = hashlib.sha256(data.getvalue()).hexdigest()
        data.seek(0)
        with (
            patch("urllib.request.urlopen", return_value=data),
            patch("subprocess.check_output", return_value="0.0.1") as run,
        ):
            with self.assertRaisesRegex(RuntimeError, "Expected Zig"):
                release_toolchains.install_zig(self.root, "zig.zip", digest)
        run.assert_called_once_with([self.root / "zig/zig.exe", "version"], text=True)

    def test_zig_integrity_is_checked_before_extraction(self):
        with (
            patch("urllib.request.urlopen", return_value=io.BytesIO(b"wrong archive")),
            patch("shutil.unpack_archive") as unpack,
            patch.object(release_toolchains.subprocess, "check_output") as run,
        ):
            with self.assertRaisesRegex(RuntimeError, "checksum"):
                release_toolchains.install_zig(self.root, "zig.zip", "0" * 64)
        unpack.assert_not_called()
        run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
