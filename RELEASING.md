# Releasing

`build.yml` builds Linux/macOS/Windows bundles on every `v*` tag and opens a **draft GitHub Release** with the installers and updater artifacts (`latest.json` + signatures) via `tauri-action`. It then uploads stable user-facing asset names: `Noctbeat-Windows-Setup.exe`, `Noctbeat-macOS.dmg`, `Noctbeat-Linux.AppImage`, `Noctbeat-Linux.deb`, `Noctbeat-Bridge-Chromium.zip` and `Noctbeat-Bridge-Firefox.zip`.

## Launch readiness checklist

The first public release is not ready until each row has current, reproducible evidence. CI on a pull request validates source and demo flows; it does not validate signed distribution, a real checkout, or installation on a clean machine.

| Gate | Required evidence | Current blocker / owner action |
| --- | --- | --- |
| Product behavior | Browse free; Stage, floating HUD and desktop lyrics require a valid premium license; verify app restart and multiple windows | The repo config still has `licenseProductId: 0`; tag builds are blocked until a real product exists, and packaged desktop builds fail closed rather than pretending premium is sellable. Create the Lemon Squeezy product and test entitlement/revocation before replacing it. |
| Public checkout | Real HTTPS Lemon Squeezy checkout and successful sandbox purchase → key email → activation → deactivation/refund handling | `branding.json` contains a placeholder product URL and ID 0. Owner must create/configure the product; never publish a guessed ID. |
| Signed updater | First signed release includes `latest.json`, platform artifacts and valid signatures; install v0.1.0, then upgrade to a later signed version and confirm the consent prompt, relaunch and data retention | Updater signing secrets are configured in GitHub Actions. Keep the private key outside the repo and backed up; remaining evidence is a clean-machine upgrade test. |
| OS distribution | Install and launch on clean macOS, Windows and Linux environments; verify permissions, extension setup, audio, uninstall and upgrade | CI currently builds/tests but does not prove all three real OS install flows. macOS Developer ID/notarization and Windows signing credentials are absent until configured. |
| Release channel | Public release is published, stable asset names match the website, updater manifest points to downloadable artifacts | No GitHub Releases exist yet. Tag only after all preceding gates pass; verify every asset URL from a clean browser. |
| Website | Production domain resolves to the deployed current site; download and buy CTAs lead to live, tested destinations; mobile and accessibility checks pass | The public domain/hosting are not active and the first public installer/checkout are unavailable. |
| Music provider rights/behavior | Test each named provider on supported browser/OS combinations, document limitations and confirm its terms permit the integration | Provider playback and search behavior may change independently. The app does not host a music catalog; do not claim universal support without fresh checks. |

Do not merge this checklist by filling in secrets or real billing identifiers in source control. Once the owner has configured provider accounts/secrets, collect evidence with a test transaction and clean-machine installs before announcing availability.

`pnpm release:validate` verifies the product ID, live checkout URL, HTTPS homepage and minisign public key. It is expected to fail with the current development placeholders. The tag workflow runs this check before packaging, requires the updater private key, and verifies the required release assets after the platform builds finish.

## Auto-update

The updater plugin is wired end-to-end:

- `tauri.conf.json → plugins.updater` holds the minisign public key and polls `releases/latest/download/latest.json`.
- `bundle.createUpdaterArtifacts: true` makes the bundler emit `.sig` updater packages.
- The app checks on launch (player window only), shows the available version/release notes, and downloads + installs + relaunches only after the user chooses Install and restart. Dismissing a version does not prompt for that same version again.

The updater private key and password are already configured as GitHub Actions secrets for this repository. Keep the private key backed up outside the repo; losing it means updates stop working. If the key is ever rotated, update the secrets with:

```
gh secret set TAURI_SIGNING_PRIVATE_KEY < noctbeat-updater.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD -b "<password or empty>"
```

(The keypair was generated with `pnpm tauri signer generate`; the matching public key is committed in `tauri.conf.json`.)

Tag builds stop before creating a public release if the private key secret is missing. Workflow-dispatch builds remain available for internal packaging and do not publish a release.

## OS signing (store-quality)

- macOS: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` for Developer ID signing + notarization.
- Windows: `WINDOWS_CERTIFICATE` + password (or a HSM/KeyVault flow) fed to `signtool`/tauri-bundler.

## Licensing (Lemon Squeezy)

1. Create a product; enable license keys.
2. Put the product checkout URL in `branding.json` → `checkoutUrl` and the numeric product id in `licenseProductId`, then run `pnpm branding`.
3. The app calls `POST {store}/v1/licenses/validate` on activate and on launch; results persist with a 72 h offline grace (`license.json` in the app config dir). Instance activation uses `licenses/activate`; deactivation `licenses/deactivate`.

Freemium gates live behind `src/premium.ts`: free users keep Browse, library, playback and the Browse lyrics side panel; Premium unlocks the fullscreen music-video stage with immersive synced lyrics, desktop lyrics and the floating HUD. Packaged desktop builds enforce the gate even while `licenseProductId` is `0`, so a misconfigured build cannot silently give away the paid tier; tag builds are blocked until the real product ID exists. Browser previews can use the explicit tier override for mockups/E2E.
