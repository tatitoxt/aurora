# Product and platform risks

This file records launch-relevant risk decisions explicitly. It is not legal advice.

## YouTube embeds in the immersive Stage

Noctbeat's immersive Stage intentionally presents lyrics and playback controls above a music-video backdrop. When the source is YouTube or YouTube Music, the app embeds the provider player and visually integrates it so the native YouTube chrome is not the focus of the experience.

YouTube's embedded-player terms restrict overlays, frames, or other elements that obscure any part of an embedded player, and they also restrict charging users for access to embedded YouTube content. Treat the current hidden-chrome presentation as an accepted platform/legal risk, not as certified compliance. Do not claim YouTube approval, affiliation, or endorsement.

The lower-risk paths are:

- direct music-video preview assets exposed by public catalog metadata;
- user-provided local video files or otherwise properly licensed videos;
- a visible, unobscured provider player if YouTube enforcement or counsel requires it.

Noctbeat itself is the product being sold: Browse, library and queue tools, synced-lyrics presentation, visual effects, floating surfaces, themes and playback controls. It does not sell, host, license, or claim ownership of third-party songs, videos, artwork, or lyrics.

## Public catalog and lyrics services

Catalog metadata/artwork, lyrics, and video previews may come from public or user-selected third-party services. Those services can rate-limit, change behavior, or enforce their own terms. Provider availability must be tested before each public release and documented honestly.
