# Noctbeat

A light desktop music player and visual stage: browse and play your local library, follow music already playing in your browser, sync lyrics, and turn the track into an immersive fullscreen experience. Open core: the engine (`crates/noctbeat-core`) is MIT-licensed; signed, licensed builds are the commercial product.

**Stack:** Tauri 2 · Rust core · React 18 + TypeScript + Vite · static landing in `site/`.

## Features

- **Browse** — Spotify-style Home and Search with local history, top tracks/artists, artist pages, album pages, category shelves and catalog search powered by Apple's public metadata API. Search surfaces your own library first, ahead of provider results.
- **Local playback** — scans mp3/flac/ogg/m4a/aac/wav, queues files and plays them through the in-app rodio engine with seek, volume, speed, shuffle, repeat and crossfade. The library watches the music folder and refreshes itself when files change on disk; unreadable tracks are skipped instead of stopping playback.
- **Queue control** — Play next / Add to queue from any track's context menu, with real priority under shuffle; drag-reorder, multi-select ranges and one-click save as `.m3u8`.
- **Radio** — start a radio from any track or artist page: seeded by listening affinity, it continues through your library avoiding recent repeats and hidden songs.
- **Daily Mixes** — up to four per-artist mixes on Home, rebuilt from your listening each day with a deterministic shuffle.
- **Noctbeat Bridge** — a small browser extension reports what is playing in the user's own YouTube/YouTube Music, Spotify, SoundCloud, Apple Music, Tidal or Amazon Music tab, and sends transport controls back to that tab. No OAuth and no stream extraction.
- **Premium visual surfaces** — fullscreen Stage with immersive synced lyrics and video backdrop, floating glass HUD, and a desktop lyrics overlay. Free users keep Browse, library, playlists and local playback.
- **Lyrics** — LRCLIB lookup with a local cache, line and karaoke presentations, and multiple lyric animations.
- **Playlists** — reorder and remove playlist items, import `.m3u/.pls/.xspf`, rename/delete playlists and drag & drop local files or folders.
- **Private listening** — a private session pauses history, stats, Wrapped and Discord Rich Presence until you turn it off. Hidden songs stay out of radio, autoplay and mixes but still play when you choose them.
- **Listen with friends** — host a LAN or web-relay session and share a short code; followers mirror track, position and play/pause when they have the song available. No accounts.
- **Library + stats** — liked tracks, play history, top tracks/artists, recent plays and a monthly Wrapped page, all stored locally.
- **Desktop integration** — global media keys where supported, MPRIS2 on Linux, tray transport controls with a live cover icon, notifications, resume-on-launch and consented auto-updates.
- **Sound + personalization** — 5-band EQ presets, sound effects, output-device picker, configurable crossfade, sleep timer in minutes or end-of-track (local playback and browser providers alike), themes/accent colors and nine UI languages.
- **Transparency** — a storage & privacy section in Settings shows exactly what the app keeps on the device, with per-category clearing.
- **Portability + support** — versioned settings backup/export-import and a privacy-redacted diagnostics copy. License keys, emails, file paths and session bearer material are not included in diagnostics.

## Content and third-party services

Noctbeat is a player, library and visual experience. It does not host or own music, lyrics, artwork or videos. Catalog metadata and artwork come from public services such as Apple/iTunes Search, lyrics from LRCLIB, browser playback stays in the user's own provider tab, and the immersive video backdrop uses the exact YouTube/YouTube Music video when that provider supplies it or a public music-video preview asset exposed by Apple's catalog when confidently matched. All third-party content belongs to its respective rights holders and remains subject to the provider's terms.

The embedded-YouTube presentation is a documented platform risk, not a compliance claim; see [docs/PRODUCT-RISKS.md](docs/PRODUCT-RISKS.md). Provider support is not uniform; see the honest compatibility matrix in [docs/PROVIDERS.md](docs/PROVIDERS.md).

Commercial/legal pages live in `site/privacy.html`, `site/terms.html`, `site/refunds.html` and `site/support.html`.

## Browser extension

For development, load `extension/` as an unpacked MV3 extension. Packaged browser-specific zips are produced by `pnpm build` in `dist/` and by release builds as `Noctbeat-Bridge-Chromium.zip` and `Noctbeat-Bridge-Firefox.zip`.

Chromium/Brave/Edge:

1. Unzip the Chromium package.
2. Open `chrome://extensions` or `edge://extensions` and enable **Developer mode**.
3. **Load unpacked** → choose the unpacked folder.

Firefox:

1. Unzip the Firefox package.
2. Open `about:debugging` → **This Firefox** → **Load Temporary Add-on**.
3. Choose the unpacked folder's `manifest.json`.

The extension talks only to the app on `127.0.0.1:17893`; playback-control POSTs require an extension origin or the bridge's custom header so ordinary websites cannot drive the local endpoint. Browser stores require explicit user confirmation; fully silent extension installation is not possible.

## Run

```bash
pnpm install
NOCTBEAT_DEMO=1 pnpm tauri dev      # demo source, no real player needed
```

Without `NOCTBEAT_DEMO` it talks to the browser bridge and OS media APIs.

## Test

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm test
pnpm build
pnpm test:site                     # Playwright landing + built-app tests; run pnpm build first
xvfb-run node e2e/app.test.mjs     # tauri-driver smoke in demo mode
```

## Honest status

The repository has CI coverage for Rust, frontend, static site, built-app Playwright flows and the Tauri shell. Real-device validation is still required for clean macOS/Windows/Linux installs, packaged extension installation, updater upgrades and each music provider with real browser profiles/accounts. Selling builds requires a real checkout/product configuration and OS signing decisions; see `RELEASING.md` for the current launch gates.

## Rename

Everything user-facing flows from `branding.json` → `pnpm branding`. See `RENAMING.md`.
