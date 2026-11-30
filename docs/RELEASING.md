# Releasing FM27 Training Assistant

## 1. Rebuild the bridge DLL (only when `bridge/` changed)

`FM27Trainer.Bridge.dll` links against local Football Manager 27 + BepInEx 6 IL2CPP assemblies, which are not
available on GitHub-hosted runners. It is therefore built on a Windows machine with FM27 + BepInEx installed,
committed in `bridge/dist/`, and embedded into the app exe at build time (`app/src/bridge_install.rs`). The app
installs and updates it in the user's FM27 folder by itself.

```powershell
pwsh tools/build-bridge.ps1 -FM27Dir "PATH_TO_FM27"
git add bridge/dist
```

The test `bridge_dist_matches_source` (`app/src/bridge_install.rs`) fails in `cargo test` and CI if `bridge/*.cs` / `*.csproj` changed without this step, so rebuild and commit `bridge/dist/` **before tagging**. If `bridge/` did not change, skip this step. The DLL is never uploaded to the release by hand.

## 2. Bump the version, tag and push

1. Bump the version in `app/Cargo.toml` and `agent/Cargo.toml` and commit your changes on `main`.
2. Create and push the release tag to trigger `.github/workflows/release.yml`:

```bash
git tag vX.Y.Z
git push origin main
git push origin vX.Y.Z
```

GitHub Actions builds:
- `FM27-Training-Assistant-Setup.exe` (Inno Setup, `installer/fm27-trainer.iss`; per-user install, no admin)
- `FM27-Training-Assistant-Windows.zip` (portable exe; also what the in-app updater downloads)
- `FM27-Training-Assistant-macOS.dmg`
- `SHA256SUMS.txt` (combined from Windows `Get-FileHash` and macOS `shasum -a 256`)

The bridge DLL no longer needs to be uploaded to the release: it ships inside the exe.
