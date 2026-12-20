"""Sign staged release files only. Missing credentials support unsigned development builds."""

import base64
import binascii
import json
import os
import re
import secrets
import shlex
import subprocess
import tempfile
from pathlib import Path

WINDOWS = ("JFFI_WINDOWS_PFX_BASE64", "JFFI_WINDOWS_PFX_PASSWORD")
MAC = ("JFFI_MAC_P12_BASE64", "JFFI_MAC_P12_PASSWORD")
NOTARY = ("JFFI_NOTARY_KEY_BASE64", "JFFI_NOTARY_KEY_ID", "JFFI_NOTARY_ISSUER_ID")


def configured(names, *, optional=False):
    present = [bool(os.environ.get(key)) for key in names]
    if any(present) and not all(present):
        raise RuntimeError(f"Incomplete signing configuration. Set all of {', '.join(names)}.")
    policy = os.environ.get("JFFI_REQUIRE_SIGNING", "").strip().lower()
    if policy not in ("", "false", "true"):
        raise RuntimeError("JFFI_REQUIRE_SIGNING must be true or false")
    if not optional and policy == "true" and not all(present):
        raise RuntimeError("Signing is required but the signing identity is missing")
    return all(present)


def status(message):
    print(message)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with Path(summary).open("a", encoding="utf-8") as file:
            print(message, file=file)


def windows(executables):
    if not configured(WINDOWS):
        status("Windows executables are unsigned.")
        return
    command = ["powershell.exe", "-NoProfile", "-NonInteractive", "-File", Path(__file__).with_name("sign-windows.ps1")]
    subprocess.run([*command, *executables], check=True)
    status("Both Windows executables have verified, timestamped Authenticode signatures.")


def secret_file(path, name):
    try:
        data = base64.b64decode("".join(os.environ[name].split()), validate=True)
    except (ValueError, binascii.Error):
        raise RuntimeError(f"Invalid base64 in {name}") from None
    if not data:
        raise RuntimeError(f"Empty signing file in {name}")
    with path.open("xb") as file:
        path.chmod(0o600)
        file.write(data)
    return path


def security(*args):
    # security import requires the P12 password in argv. Do not include arguments
    # or captured diagnostics in a CalledProcessError or a shared runner log.
    result = subprocess.run(["security", *args], capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"macOS security {args[0]} failed")
    return result.stdout


def notarize(image, directory):
    key = secret_file(directory / "AuthKey.p8", NOTARY[0])
    try:
        report = subprocess.check_output([
            "xcrun", "notarytool", "submit", image, "--key", key, "--key-id", os.environ[NOTARY[1]],
            "--issuer", os.environ[NOTARY[2]], "--wait", "--output-format", "json",
        ], stderr=subprocess.PIPE)
    except subprocess.CalledProcessError:
        raise RuntimeError("Apple notarization failed. Check notarytool credentials and connectivity.") from None
    if json.loads(report).get("status") != "Accepted":
        raise RuntimeError("Apple did not accept the disk image for notarization")
    for action in ("staple", "validate"):
        subprocess.run(["xcrun", "stapler", action, image], check=True)


def mac(bundle, image, create_image):
    sign = configured(MAC)
    submit = configured(NOTARY, optional=True)
    if submit and not sign:
        raise RuntimeError("Notarization requires a Developer ID Application certificate")
    verify = ["codesign", "--verify", "--deep", "--strict"]
    if not sign:
        subprocess.run(["codesign", "--force", "--sign", "-", bundle], check=True)
        subprocess.run([*verify, bundle], check=True)
        create_image(bundle).rename(image)
        status("The Mac app is ad hoc signed without notarization.")
        return

    with tempfile.TemporaryDirectory() as temp:
        directory = Path(temp)
        certificate = secret_file(directory / "developer.p12", MAC[0])
        keychain = directory / "signing.keychain-db"
        password = secrets.token_hex(24)
        previous = shlex.split(security("list-keychains", "-d", "user"))
        security("create-keychain", "-p", password, keychain)
        try:
            security("unlock-keychain", "-p", password, keychain)
            security("list-keychains", "-d", "user", "-s", keychain, *previous)
            security("import", certificate, "-k", keychain, "-P", os.environ[MAC[1]], "-T", "/usr/bin/codesign")
            security("set-key-partition-list", "-S", "apple-tool:,apple:,codesign:", "-s", "-k", password, keychain)
            identities = security("find-identity", "-v", "-p", "codesigning", keychain)
            matches = re.findall(r'([A-Fa-f0-9]{40})\s+"Developer ID Application:', identities)
            if len(matches) != 1:
                raise RuntimeError("Expected one valid Developer ID Application identity")
            codesign = ["codesign", "--force", "--timestamp", "--sign", matches[0], "--keychain", keychain]
            hardened = [*codesign, "--options", "runtime"]
            subprocess.run([*hardened, "--identifier", "com.archways404.jffi.engine",
                            bundle / "Contents/MacOS/jffi-engine"], check=True)
            subprocess.run([*hardened, bundle], check=True)
            subprocess.run([*verify, bundle], check=True)
            create_image(bundle).rename(image)
            subprocess.run([*codesign, image], check=True)
            if submit:
                notarize(image, directory)
            subprocess.run(["codesign", "--verify", "--strict", image], check=True)
            subprocess.run(["hdiutil", "verify", "-quiet", image], check=True)
        finally:
            try:
                security("list-keychains", "-d", "user", "-s", *previous)
            finally:
                security("delete-keychain", keychain)
    status("Developer ID app and disk image verified. " + ("Notarization verified." if submit else "No notarization."))
