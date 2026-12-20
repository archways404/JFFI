# Release signing

JFFI builds without signing credentials. By default the Windows executables are unsigned and the Mac app has an ad hoc signature without Apple notarization. SmartScreen or Gatekeeper may warn about these downloads. An ad hoc signature provides no verified publisher identity.

## Verify a download

Download the package and `SHA256SUMS.txt` from the same trusted release. Compare the digest for the exact filename with the corresponding line. A matching checksum detects corrupted downloads. It cannot authenticate the publisher by itself.

**Windows** — run these commands in PowerShell in a folder containing the downloaded ZIP and the two extracted executables.

```powershell
Get-FileHash -Algorithm SHA256 .\JFFI-*.zip
Get-AuthenticodeSignature .\jffi.exe, .\jffi-engine.exe |
    Format-List Path, Status, SignerCertificate, TimeStamperCertificate
```

For a signed release, check for `Valid`, the expected publisher and a timestamp on both files. `NotSigned` is expected only if the release is described as unsigned.

**macOS** — run these commands from the download folder after copying JFFI into Applications.

```sh
shasum -a 256 JFFI-*.dmg
codesign --verify --deep --strict /Applications/JFFI.app
codesign --display --verbose=4 /Applications/JFFI.app
```

For a Developer ID release, check the displayed authority and team identifier. For a notarized disk image, also run `xcrun stapler validate JFFI-*.dmg` with just that image in the folder. If the hash or advertised signature does not match, stop and [report the problem privately](../SECURITY.md).

## Enable release signing

Add the following **Actions secrets** under **Settings → Secrets and variables → Actions** in the release repository. Configure each platform independently. Leave unused groups entirely unset. A partial group, an invalid certificate or a failed verification stops packaging. Review the [workflow](../.github/workflows/release.yml), [signing helper](../scripts/signing.py) and all changes that could run with signing access.

| Purpose | Secret | Value |
| --- | --- | --- |
| Windows | `JFFI_WINDOWS_PFX_BASE64` | Base64 of a password-protected PFX with one code-signing private key and its certificate chain |
| Windows | `JFFI_WINDOWS_PFX_PASSWORD` | PFX password |
| Mac | `JFFI_MAC_P12_BASE64` | Base64 of a password-protected P12 with one Developer ID Application identity and private key |
| Mac | `JFFI_MAC_P12_PASSWORD` | P12 password |
| Apple notarization | `JFFI_NOTARY_KEY_BASE64` | Base64 of an App Store Connect team API private key file (`.p8`) |
| Apple notarization | `JFFI_NOTARY_KEY_ID` | App Store Connect key ID |
| Apple notarization | `JFFI_NOTARY_ISSUER_ID` | Team API issuer ID |

Base64 is reversible. Keep certificates, passwords and API keys out of Git, logs, screenshots and issues. Use a private, trusted machine to encode the file. With the GitHub CLI signed in to the intended repository, pipe the output directly to a secret. The examples below use files stored outside the checkout.

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("$HOME\signing\JFFI.pfx")) |
    gh secret set JFFI_WINDOWS_PFX_BASE64
gh secret set JFFI_WINDOWS_PFX_PASSWORD
```

```sh
base64 < "$HOME/signing/JFFI.p12" | gh secret set JFFI_MAC_P12_BASE64
gh secret set JFFI_MAC_P12_PASSWORD
```

Use the same method for the optional notarization key. Restrict who can change workflows and write to release branches. On a shared repository, consider protected GitHub environments with approval and branch restrictions before adding high-value signing keys. The steps above configure repository secrets.

### Packaging behavior

- **Windows** — [SignTool](../scripts/sign-windows.ps1) signs staged copies of both executables with SHA-256 and a DigiCert RFC 3161 timestamp. It verifies the signature, certificate and timestamp, then removes the temporary certificate store. This path requires a certificate that permits PFX export. A hardware key or cloud signing service requires its provider’s integration.
- **Mac** — the helper imports the identity into a temporary keychain, signs the engine and app with hardened runtime and secure timestamps, verifies the app and signs the disk image. It restores the previous keychain search list and removes the temporary keychain. [Local builds](development.md#macos-signing) can use a keychain identity directly.
- **Notarization** — with all three additional Apple secrets, the helper submits the signed disk image to Apple, waits for acceptance, staples the ticket and verifies it. Without those secrets the disk image can be Developer ID signed without notarization.

Use a [package-only build](releases.md#what-runs-on-github) first. Check each packaging job’s summary, then verify the downloaded files. Once both platforms have working certificates, set the Actions **variable** `JFFI_REQUIRE_SIGNING` to `true` to reject builds with missing identities. Notarization remains a separate option. Leave this variable unset or set it to `false` while unsigned builds are allowed.
