# Noctbeat Bridge — store listing draft

## Short description
Connects music tabs to the Noctbeat desktop app.

## Full description
Noctbeat Bridge lets the Noctbeat desktop app follow and control music playing in your browser.

Supported music sites: YouTube Music, YouTube, Spotify Web, SoundCloud, Apple Music Web, Tidal and Amazon Music.

Provider support is matrixed honestly in the repository: most transport/search integrations are implemented for the named providers, while Amazon Music is currently partial/experimental. Provider websites can change independently and may require compatibility updates.

The extension reads the current song's title, artist, album, artwork and playback position, then sends that playback state to the Noctbeat app running on the same computer at 127.0.0.1. It can also perform play/pause, next and previous actions when the user asks Noctbeat to control playback.

Noctbeat Bridge does not use an account, does not show ads and does not send browsing data to a remote server. Playback metadata stays on the user's computer.

## Browser support
- Chrome Web Store package: `noctbeat-bridge-chromium.zip`
- Microsoft Edge Add-ons package: `noctbeat-bridge-chromium.zip`
- Brave / Arc / Vivaldi manual install: same Chromium package
- Firefox AMO package: `noctbeat-bridge-firefox.zip`

## Privacy practices
Data used for core functionality: website activity on supported music sites, limited to current-track metadata and playback state. Data is transmitted only to the local Noctbeat desktop app at 127.0.0.1. No remote analytics, advertising or tracking.

## Permission justification
- Content scripts on supported music sites: required to read Media Session metadata, playback position and the site's own playback controls.
- Host access to `http://127.0.0.1:17893/*`: required because content scripts cannot directly use Private Network Access in supported browsers; the background worker forwards playback state to the local app.
- No broad browser history, tabs, bookmarks, cookies or identity permissions are requested.

## Manual install QA
1. Extract the zip.
2. Chromium: open `chrome://extensions` (or `brave://extensions` / `edge://extensions`), enable Developer mode, choose Load unpacked and select the extracted folder.
3. Firefox: use the signed AMO build for normal installation. For development only, open `about:debugging#/runtime/this-firefox` and load the manifest temporarily.
4. Open YouTube Music or SoundCloud, play a song, and confirm Noctbeat shows one connected browser tab.
