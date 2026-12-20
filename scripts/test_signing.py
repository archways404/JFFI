"""Packaging tests never use the developer's keychain or signing secrets."""

import base64
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import signing

ORIGINAL_SECURITY = signing.security


class Signing(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.bundle = self.home / "JFFI.app"
        self.image = self.home / "package.dmg"
        self.windows = [self.home / "jffi.exe", self.home / "jffi-engine.exe"]
        self.enterContext(patch.dict(os.environ, {
            k: "" for k in (*signing.WINDOWS, *signing.MAC, *signing.NOTARY,
                            "JFFI_REQUIRE_SIGNING", "GITHUB_STEP_SUMMARY")
        }))
        self.run = self.enterContext(patch.object(subprocess, "run"))
        self.security = self.enterContext(patch.object(signing, "security", side_effect=self.keychain))
        self.output = self.enterContext(patch.object(subprocess, "check_output"))

    @staticmethod
    def configure(keys):
        for key in keys:
            os.environ[key] = base64.b64encode(b"fixture").decode() if key.endswith("BASE64") else "test-secret"

    @staticmethod
    def keychain(action, *args):
        if action == "find-identity":
            return '1) ' + 'A' * 40 + ' "Developer ID Application: Sample"'
        if action == "list-keychains" and "-s" not in args:
            return '"login chain"\n"other"'
        return ""

    def image_for(self, bundle):
        self.assertEqual(bundle, self.bundle)
        staged = self.home / "staged.dmg"
        staged.write_bytes(b"fixture")
        return staged

    def test_unsigned_and_ad_hoc_defaults_require_no_secrets(self):
        signing.windows(self.windows)
        self.run.assert_not_called()
        signing.mac(self.bundle, self.image, self.image_for)
        self.assertEqual(self.image.read_bytes(), b"fixture")
        self.security.assert_not_called()
        self.output.assert_not_called()
        self.assertEqual(self.run.call_args_list[0].args[0], ["codesign", "--force", "--sign", "-", self.bundle])

    def test_incomplete_credentials_and_required_signatures_stop_packaging(self):
        for names in (signing.WINDOWS, signing.MAC, signing.NOTARY):
            for name in names:
                with self.subTest(secret=name), patch.dict(os.environ, {name: "incomplete"}):
                    with self.assertRaisesRegex(RuntimeError, "Incomplete"):
                        signing.configured(names)
        with patch.dict(os.environ, JFFI_REQUIRE_SIGNING="true"):
            with self.assertRaisesRegex(RuntimeError, "required"):
                signing.windows(self.windows)
            with self.assertRaisesRegex(RuntimeError, "required"):
                signing.mac(self.bundle, self.image, self.image_for)
        self.configure(signing.NOTARY)
        with self.assertRaisesRegex(RuntimeError, "Developer ID"):
            signing.mac(self.bundle, self.image, self.image_for)
        self.run.assert_not_called()

    def test_windows_uses_both_staged_paths_and_never_ignores_signing_errors(self):
        self.configure(signing.WINDOWS)
        self.run.side_effect = subprocess.CalledProcessError(1, ["sign"])
        with self.assertRaises(subprocess.CalledProcessError):
            signing.windows(self.windows)
        self.assertEqual(self.run.call_args.args[0][-2:], self.windows)
        self.assertNotIn("test-secret", str(self.run.call_args))
        self.assertTrue(self.run.call_args.kwargs["check"])

    def test_signed_mac_app_before_image_then_notary_and_stapling(self):
        self.configure(signing.MAC + signing.NOTARY)
        self.output.return_value = b'{"status":"Accepted"}'
        signing.mac(self.bundle, self.image, self.image_for)
        commands = [c.args[0] for c in self.run.call_args_list]
        self.assertEqual([cmd[-1] for cmd in commands[:4]],
                         [self.bundle / "Contents/MacOS/jffi-engine", self.bundle, self.bundle, self.image])
        self.assertTrue(all("--options" in cmd and "runtime" in cmd for cmd in commands[:2]))
        self.assertIn("--timestamp", commands[3])
        self.assertIn("--wait", self.output.call_args.args[0])
        self.assertIn(["xcrun", "stapler", "staple", self.image], commands)
        self.assertIn(["xcrun", "stapler", "validate", self.image], commands)
        self.assertEqual(self.security.call_args_list[-2].args, ("list-keychains", "-d", "user", "-s", "login chain", "other"))
        self.assertEqual(self.security.call_args.args[0], "delete-keychain")
        self.assertFalse(self.security.call_args.args[1].parent.exists())

    def test_mac_certificate_only_does_not_attempt_notarization(self):
        self.configure(signing.MAC)
        signing.mac(self.bundle, self.image, self.image_for)
        self.output.assert_not_called()
        self.assertEqual(self.security.call_args.args[0], "delete-keychain")

    def test_rejected_notarization_stops_the_build_and_cleans_up(self):
        self.configure(signing.MAC + signing.NOTARY)
        self.output.return_value = b'{"status":"Invalid"}'
        with self.assertRaisesRegex(RuntimeError, "did not accept"):
            signing.mac(self.bundle, self.image, self.image_for)
        self.assertEqual(self.security.call_args.args[0], "delete-keychain")
        self.assertFalse(self.security.call_args.args[1].parent.exists())
        self.assertNotIn("staple", str(self.run.call_args_list))

    def test_security_errors_do_not_report_passwords(self):
        self.run.return_value = subprocess.CompletedProcess([], 1, stderr="test-secret")
        with self.assertRaisesRegex(RuntimeError, "security import failed") as error:
            ORIGINAL_SECURITY("import", "-P", "test-secret")
        self.assertNotIn("test-secret", str(error.exception))

    def test_notarytool_failure_does_not_report_api_credentials(self):
        self.configure(signing.MAC + signing.NOTARY)
        self.output.side_effect = subprocess.CalledProcessError(1, ["notarytool", "--key-id", "test-secret"])
        with self.assertRaisesRegex(RuntimeError, "notarization failed") as error:
            signing.mac(self.bundle, self.image, self.image_for)
        self.assertNotIn("test-secret", str(error.exception))
        self.assertEqual(self.security.call_args.args[0], "delete-keychain")

    def test_empty_and_malformed_certificates_are_rejected(self):
        for value in ("!", "   "):
            with patch.dict(os.environ, JFFI_MAC_P12_BASE64=value):
                with self.assertRaises(RuntimeError):
                    signing.secret_file(self.home / "test.p12", signing.MAC[0])
        self.assertFalse((self.home / "test.p12").exists())
