# Packaging, Checksums & Windows Code Signing

This directory contains the Windows package-manager manifests and release integrity instructions for **ATLAS (`atlas-windows-x64.exe`)**.

---

## 1. Release Checksums (`SHA256SUMS.txt`)

The GitHub Actions workflow [`.github/workflows/release.yml`](../.github/workflows/release.yml) builds `atlas-windows-x64.exe` from a tagged release (`v*`), optionally Authenticode-signs the binary, and publishes **`SHA256SUMS.txt`** alongside it.

Users can verify a downloaded binary in PowerShell:

```powershell
$expected = (Get-Content .\SHA256SUMS.txt | Select-String 'atlas-windows-x64\.exe').ToString().Split()[0].ToLower()
$actual = (Get-FileHash .\atlas-windows-x64.exe -Algorithm SHA256).Hash.ToLower()
if ($actual -eq $expected) { "OK: $actual" } else { throw "MISMATCH: expected $expected, got $actual" }
```

### SLSA Build Provenance Attestation

Tagged releases also generate a cryptographic SLSA build provenance attestation via `actions/attest@v4` bound to the exact workflow run and commit. Verify with the GitHub CLI:

```powershell
gh attestation verify .\atlas-windows-x64.exe --owner dark13b
```

---

## 2. Windows Authenticode Code Signing

Signing `atlas-windows-x64.exe` eliminates Windows SmartScreen "Unknown publisher" warnings and gives users cryptographic proof of provenance.

> **Important:** Always sign `atlas-windows-x64.exe` **before** computing `SHA256SUMS.txt`, because Authenticode embeds the signature inside the PE file and changes its SHA-256 hash.

### Option A: Local Signing with `signtool.exe` (Windows SDK)

1. Install the Windows 10/11 SDK (`signtool.exe` is under `C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64\`).
2. Obtain an Authenticode code-signing certificate:
   - **Open-source projects:** [SignPath Foundation](https://signpath.org/) (free for qualifying OSS) or **Azure Trusted Signing**.
   - **Commercial:** Standard OV/EV hardware-backed certificate (HSM / YubiKey / Azure Key Vault).
3. Sign with SHA-256 digest and an RFC 3161 timestamp server so signatures remain valid after certificate expiry:
   ```powershell
   signtool.exe sign `
     /fd SHA256 `
     /tr https://timestamp.digicert.com `
     /td SHA256 `
     /d "ATLAS PC Auditor & Cleaner" `
     /du "https://github.com/dark13b/Rust-PC-Cleaner" `
     /f path\to\certificate.pfx `
     /p "$env:CERT_PASSWORD" `
     .\dist\atlas-windows-x64.exe
   ```
   *(For hardware tokens / EV certs installed in the Windows Certificate Store, replace `/f` and `/p` with `/a` or `/sha1 <THUMBPRINT>`.)*
4. Verify the signature:
   ```powershell
   signtool.exe verify /pa /v .\dist\atlas-windows-x64.exe
   Get-AuthenticodeSignature .\dist\atlas-windows-x64.exe | Format-List Status, SignerCertificate, TimeStamperCertificate
   ```

### Option B: CI Signing in `.github/workflows/release.yml`

`.github/workflows/release.yml` signs `atlas-windows-x64.exe` **before** generating `SHA256SUMS.txt` and SLSA attestations, supporting two modes:

1. **SignPath Foundation (OSS Authenticode — Preferred):**
   Enabled automatically when `secrets.SIGNPATH_API_TOKEN` and `vars.SIGNPATH_ORGANIZATION_ID` are configured (optional `vars.SIGNPATH_PROJECT_SLUG`, default `atlas`, and `vars.SIGNPATH_POLICY_SLUG`, default `release-signing`). The workflow uploads the unsigned build artifact, submits it via `signpath/github-action-submit-signing-request@v3`, and validates the returned binary with `Get-AuthenticodeSignature`.
   - **Signing Policy:** Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/). Only tagged release builds from this repository's official GitHub Actions workflow are submitted for signing.
2. **PFX Certificate Fallback:**
   Used when SignPath is not configured and both `secrets.WINDOWS_CERT_PFX_BASE64` and `secrets.WINDOWS_CERT_PASSWORD` are set.

If neither signing configuration is present (such as on forks or dry runs), the workflow skips signing cleanly and still publishes `atlas-windows-x64.exe`, `SHA256SUMS.txt`, and SLSA provenance.

Users can verify the Authenticode signature of a signed release in PowerShell:

```powershell
Get-AuthenticodeSignature .\atlas-windows-x64.exe | Format-List Status, SignerCertificate, TimeStamperCertificate
```

---

## 3. WinGet Manifest (`packaging/winget/`)

Manifests follow the official WinGet 1.6.0 multi-file schema under:
`packaging/winget/manifests/d/dark13b/ATLAS/<version>/`

After publishing a GitHub Release, `.github/workflows/release.yml` automatically prepares validated WinGet and Scoop manifests as the `packaging-manifests-<version>` workflow artifact. If `secrets.WINGET_TOKEN` is configured, it submits the WinGet update via `vedantmgoyal9/winget-releaser@v2`; if `secrets.SCOOP_BUCKET_TOKEN` and `vars.SCOOP_BUCKET_REPO` are configured, it pushes the updated `bucket/atlas.json` automatically.

For manual validation or submission:
1. Copy the SHA-256 hash from the release's `SHA256SUMS.txt` into `dark13b.ATLAS.installer.yaml` (`InstallerSha256`, uppercase or lowercase 64-hex).
2. Validate locally with WinGet:
   ```powershell
   winget validate --manifest .\packaging\winget\manifests\d\dark13b\ATLAS\1.3.0
   ```
3. Test local installation (requires Developer Mode or local manifest policy enabled):
   ```powershell
   winget install --manifest .\packaging\winget\manifests\d\dark13b\ATLAS\1.3.0
   ```
4. Submit a pull request to [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs) with the three manifest files.

---

## 4. Scoop Manifest (`packaging/scoop/atlas.json`)

After publishing a GitHub Release:
1. Update `version` and `architecture.64bit.hash` in `packaging/scoop/atlas.json` from `SHA256SUMS.txt` (or run Scoop's `checkver -u` which parses `SHA256SUMS.txt` automatically).
2. Test locally with Scoop:
   ```powershell
   scoop install .\packaging\scoop\atlas.json
   atlas selftest
   ```
3. Publish to a Scoop bucket (or submit to `scoop-extras`).
