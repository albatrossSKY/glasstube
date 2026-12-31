# Release Code Signing & Notarization

GlassTube's GitHub Actions release workflow (`.github/workflows/release.yml`) automatically signs Windows binaries (Authenticode) and signs + notarizes macOS `.app`/`.dmg` bundles whenever the corresponding GitHub Repository Secrets are configured.

When signing secrets are not configured (for example on forks or before certificates are provisioned), builds still succeed cleanly:
- **Windows:** emits a CI notice and ships an unsigned portable `.zip` with `SHA256SUMS.txt`.
- **macOS:** applies an ad-hoc signature (`codesign --force --deep --sign -`) so Apple Silicon Macs do not reject the binary with a linker-signature error.

---

## Windows Authenticode Signing

Configure these secrets under **Repository Settings → Secrets and variables → Actions**:

| Secret | Description |
| :--- | :--- |
| `WINDOWS_CERT_PFX_BASE64` | Base64-encoded PKCS#12 (`.pfx`) code-signing certificate |
| `WINDOWS_CERT_PASSWORD` | Password protecting the `.pfx` file |

### Exporting & Encoding Your `.pfx`
```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes("codesign.pfx")) | Set-Clipboard
```

During the release build, `signtool.exe` signs `glasstube.exe` with SHA-256 and an RFC 3161 DigiCert timestamp (`http://timestamp.digicert.com`), verifies the signature with `signtool verify /pa /v`, and deletes the temporary `.pfx` file before packaging.

### Verifying a Downloaded Windows Binary
```powershell
Get-AuthenticodeSignature .\glasstube.exe | Format-List
```

---

## macOS Developer ID Signing & Apple Notarization

Configure these secrets under **Repository Settings → Secrets and variables → Actions**:

| Secret | Description |
| :--- | :--- |
| `APPLE_CERT_P12_BASE64` | Base64-encoded `.p12` containing your **Developer ID Application** certificate and private key |
| `APPLE_CERT_PASSWORD` | Export password for the `.p12` file |
| `APPLE_ID` | Apple Developer account email address |
| `APPLE_TEAM_ID` | 10-character Apple Developer Team ID |
| `APPLE_APP_PASSWORD` | App-specific password generated at [appleid.apple.com](https://appleid.apple.com) for `notarytool` |

### Encoding Your `.p12`
```bash
base64 -i DeveloperIDApplication.p12 | pbcopy
```

During the release build:
1. A temporary isolated keychain is created in `$RUNNER_TEMP` and deleted via `trap` on exit.
2. `GlassTube.app` is signed with `--options runtime --timestamp` (Hardened Runtime enabled) and verified with `codesign --verify --deep --strict`.
3. The `.dmg` is created, signed, submitted to Apple's Notary Service via `xcrun notarytool submit --wait`, and stapled with `xcrun stapler staple`.

### Verifying a Downloaded macOS Bundle
```bash
codesign --verify --deep --strict --verbose=2 /Applications/GlassTube.app
spctl --assess -vvv /Applications/GlassTube.app
```
