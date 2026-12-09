# Provider compatibility matrix

This matrix distinguishes implemented integration paths from live validation. Web music providers change their DOM and playback behavior frequently; do not claim a row is fully supported until it has been re-tested on a clean browser profile with a real account.

| Provider | Now-playing metadata | Transport controls | Search/play from Noctbeat | Video backdrop path | Current validation status |
| --- | --- | --- | --- | --- | --- |
| YouTube Music | Implemented through Media Session + media element | Implemented selectors | Implemented SPA/search selectors | Exact YouTube embed when the active tab supplies the video | Needs live account regression test before release |
| YouTube | Implemented through Media Session + media element | Implemented selectors | Implemented search selectors | Exact YouTube embed when the active tab supplies the video | Needs live regression test before release |
| Spotify Web | Implemented through Media Session + media element | Implemented selectors | Implemented SPA/search selectors | Public catalog music-video preview when confidently matched | Needs live account regression test before release |
| SoundCloud | Implemented through Media Session + media element | Implemented selectors | Implemented SPA/search selectors + sign-in-wall dismissal | Public catalog music-video preview when confidently matched | Needs live regression test before release |
| Apple Music Web | Implemented through Media Session + media element | Implemented selectors | Implemented locale-aware search selectors | Public catalog music-video preview when confidently matched | Needs live account regression test before release |
| Tidal | Implemented through Media Session + media element | Implemented selectors | Implemented search selectors | Public catalog music-video preview when confidently matched | Needs live account regression test before release |
| Amazon Music | Intended through Media Session + media element | **Not implemented yet** | Best-effort selectors across regional Amazon hosts | Public catalog music-video preview when confidently matched | Experimental; document as partial until manual testing passes |

## Release rule

Before a public release, run this manual matrix on macOS and Windows at minimum, plus Linux where WebKitGTK behavior matters:

1. Install the exact packaged Bridge zip in Chrome/Brave or Edge and Firefox.
2. Open each provider in a clean profile, sign in where required, play a known track, pause/resume, skip next/previous, and confirm position/duration/artwork in Noctbeat.
3. Search the same track from Noctbeat and confirm the provider starts it without unexpected login walls or wrong-version matches.
4. Enter the immersive Stage and document which video path was used.
5. Record provider/browser/date/account type in the release notes or internal QA evidence. Do not mark the matrix green from code inspection alone.

## Principles

- Provider playback stays in the user's own browser tab/account.
- Noctbeat does not bypass paywalls, ads, DRM or provider access controls.
- Selectors are fragile integration surfaces, not stable third-party APIs. Breakage should be treated as a compatibility regression, not as a reason to scrape or circumvent the provider.
