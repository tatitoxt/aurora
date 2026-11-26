# Releasing

`build.yml` builds Linux/macOS/Windows bundles on every `v*` tag and opens a **draft GitHub Release** with the installers and updater artifacts (`latest.json` + signatures) via `tauri-action`.

## Launch readiness checklist

The first public release is not ready until each row has current, reproducible evidence. CI on a pull request validates source and demo flows; it does not validate signed distribution, a real checkout, or installation on a clean machine.

| Gate | Required evidence | Current blocker / owner action |
| --- | --- | --- |
| Product behavior | Browse free; Stage, floating HUD and desktop lyrics require a valid premium license; verify app restart and multiple windows | The repo config still has `licenseProductId: 0`, which intentionally leaves premium gates open for development. Create the Lemon Squeezy product and test entitlement/revocation before replacing it. |
| Public checkout | Real HTTPS Lemon Squeezy checkout and successful sandbox purchase → key email → activation → deactivation/refund handling | `branding.json` contains a placeholder product URL and ID 0. Owner must create/configure the product; never publish a guessed ID. |
| Signed updater | First signed release includes `latest.json`, platform artifacts and valid signatures; install v0.1.0, then upgrade to a later signed version and confirm relaunch/data retention | Add `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` to GitHub Actions secrets. Keep the private key outside the repo and backed up. |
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
- The app checks on launch (player window only), downloads + installs in the background, then relaunches.

One manual step before the first release — add the private key as a repo secret:

```
gh secret set TAURI_SIGNING_PRIVATE_KEY < noctbeat-updater.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD -b "<password or empty>"
```

(The keypair was generated with `pnpm tauri signer generate`; the private key lives outside the repo — keep it safe, losing it means updates stop working. The matching public key is already committed in `tauri.conf.json`.)

Until the private key exists, tag builds stop before creating a public release. Workflow-dispatch builds remain available for internal packaging and do not publish a release.

## OS signing (store-quality)

- macOS: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` for Developer ID signing + notarization.
- Windows: `WINDOWS_CERTIFICATE` + password (or a HSM/KeyVault flow) fed to `signtool`/tauri-bundler.

## Licensing (Lemon Squeezy)

1. Create a product; enable license keys.
2. Put the product checkout URL in `branding.json` → `checkoutUrl` and the numeric product id in `licenseProductId`, then run `pnpm branding`.
3. The app calls `POST {store}/v1/licenses/validate` on activate and on launch; results persist with a 72 h offline grace (`license.json` in the app config dir). Instance activation uses `licenses/activate`; deactivation `licenses/deactivate`.

Freemium gates live behind `src/premium.ts`: free users keep Browse, library, playback and the Browse lyrics side panel; Premium unlocks the fullscreen music-video stage with immersive synced lyrics, desktop lyrics and the floating HUD. While `licenseProductId` is `0` the gates intentionally stay open for everyone — there is nothing to buy or validate yet. Setting the real product id activates enforcement automatically in the next build.
