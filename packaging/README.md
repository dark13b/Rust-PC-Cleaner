# Packaging, Checksums & Windows Code Signing

This directory contains the Windows package-manager manifests and release integrity instructions for **ATLAS (`atlas-windows-x64.exe`)** and the native GPUI desktop binary **ATLAS Storage Guardian (`atlas-desktop-windows-x64.exe`)**.

---

## 1. Release Checksums (`SHA256SUMS.txt`)

The GitHub Actions workflow [`.github/workflows/release.yml`](../.github/workflows/release.yml) builds `atlas-windows-x64.exe`, `atlas-gui-windows-x64.exe`, and `atlas-desktop-windows-x64.exe` from a tagged release (`v*`), optionally Authenticode-signs all three binaries, and publishes **`SHA256SUMS.txt`** alongside them.

Users can verify downloaded binaries in PowerShell:

```powershell
foreach ($bin in @('atlas-windows-x64.exe', 'atlas-desktop-windows-x64.exe')) {
  $expected = (Get-Content .\SHA256SUMS.txt | Select-String ([regex]::Escape($bin))).ToString().Split()[0].ToLower()
  $actual = (Get-FileHash .\$bin -Algorithm SHA256).Hash.ToLower()
  if ($actual -eq $expected) { "OK: $bin ($actual)" } else { throw "MISMATCH for ${bin}: expected $expected, got $actual" }
}
```

### SLSA Build Provenance Attestation

Tagged releases also generate cryptographic SLSA build provenance attestations via `actions/attest@v4` for all three release executables bound to the exact workflow run and commit. Verify with the GitHub CLI:

```powershell
gh attestation verify .\atlas-windows-x64.exe --owner dark13b
gh attestation verify .\atlas-desktop-windows-x64.exe --owner dark13b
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

## 3. WinGet Manifests (`packaging/winget/`)

Manifests follow the official WinGet 1.6.0 multi-file schema under:
- `packaging/winget/manifests/d/dark13b/ATLAS/<version>/` (`dark13b.ATLAS` — `atlas-windows-x64.exe`, CLI/SPA/MCP)
- `packaging/winget/manifests/d/dark13b/ATLAS.Desktop/<version>/` (`dark13b.ATLAS.Desktop` — `atlas-desktop-windows-x64.exe`, native GPUI app)

> **Why two package IDs?** WinGet 1.6.0 rejects duplicate `Architecture: x64` `InstallerType: portable` `.exe` entries within a single `PackageIdentifier`. Keeping `dark13b.ATLAS` and `dark13b.ATLAS.Desktop` as companion manifests satisfies the schema cleanly.

> **Template placeholder hash note:** The initial `atlas-desktop-windows-x64.exe` SHA-256 in the committed `1.3.0` templates uses all zeros (`0000...0000`) until the next tagged release workflow stamps the real signed binary checksum from `SHA256SUMS.txt`.

After publishing a GitHub Release, `.github/workflows/release.yml` automatically prepares and validates both WinGet manifest directories and the Scoop manifest as the `packaging-manifests-<version>` workflow artifact. If `secrets.WINGET_TOKEN` is configured, it submits the `dark13b.ATLAS` WinGet update via `vedantmgoyal9/winget-releaser@v2`; if `secrets.SCOOP_BUCKET_TOKEN` and `vars.SCOOP_BUCKET_REPO` are configured, it pushes the updated `bucket/atlas.json` automatically.

For manual validation or submission:
1. Copy the SHA-256 hashes from the release's `SHA256SUMS.txt` into `dark13b.ATLAS.installer.yaml` and `dark13b.ATLAS.Desktop.installer.yaml` (`InstallerSha256`, uppercase or lowercase 64-hex).
2. Validate both locally with WinGet:
   ```powershell
   winget validate --manifest .\packaging\winget\manifests\d\dark13b\ATLAS\1.3.0
   winget validate --manifest .\packaging\winget\manifests\d\dark13b\ATLAS.Desktop\1.3.0
   ```
3. Test local installation (requires Developer Mode or local manifest policy enabled):
   ```powershell
   winget install --manifest .\packaging\winget\manifests\d\dark13b\ATLAS\1.3.0
   winget install --manifest .\packaging\winget\manifests\d\dark13b\ATLAS.Desktop\1.3.0
   ```
4. Submit a pull request to [`microsoft/winget-pkgs`](https://github.com/microsoft/winget-pkgs) with each package's three manifest files.

---

## 4. Scoop Manifest (`packaging/scoop/atlas.json`)

The Scoop manifest installs **both** `atlas-windows-x64.exe` (`atlas` shim) and `atlas-desktop-windows-x64.exe` (`atlas-desktop` shim + **ATLAS Storage Guardian** shortcut).

After publishing a GitHub Release:
1. Update `version` and both entries of `architecture.64bit.hash` in `packaging/scoop/atlas.json` from `SHA256SUMS.txt` (or run Scoop's `checkver -u` which parses both checksums from `SHA256SUMS.txt` automatically).
2. Test locally with Scoop:
   ```powershell
   scoop install .\packaging\scoop\atlas.json
   atlas selftest
   atlas-desktop
   ```
3. Publish to a Scoop bucket (or submit to `scoop-extras`).
