# Noctbeat launch site design contract

## Design read

Premium desktop music companion for listeners who want an ambient, immersive music experience. The visual world comes from the Noctbeat Stage: dark rooms, album light, lyrics, restrained metallic warmth. The page should feel like an invitation into a song while remaining direct about service dependencies, tiers and launch readiness.

## System

- **Palette:** `#08090b` page background; `#0d0f12` section background; `#f3f0ec` primary text; `#a19e9a` body copy; `#c9bdab` warm accent for editorial separators and key moments; `rgba(255,255,255,.1)` separators.
- **Typography:** DM Sans for interface and body; Manrope for display. Self-hosted/system fallback strategy remains acceptable while web fonts load.
- **Layout:** asymmetrical two-column hero with product stage as dominant visual; editorial sections alternate product explanation, experiential demo, practical setup and pricing.
- **Motion:** slow marquee, one subtle scroll cue, smooth in-page movement; disable decorative motion under `prefers-reduced-motion`.
- **Accessibility:** semantic headings/nav/details, visible focus, skip link, bilingual language attribute, keyboard-operable menu, no motion requirement to understand content.
- **Trust:** never present placeholder checkout/downloads as live. State clearly that Noctbeat controls playback through supported service tabs and is not a music catalog.
- **Tier contract:** Browse/library/search/local playback/queue/playlists/Browse lyrics free; Stage video + synced immersive lyrics, HUD and desktop lyrics premium.

## Signature detail

A music-video frame sits in the hero at a slight angle, with a smaller floating Noctbeat HUD crossing its edge. This previews the two paid experiences together and gives the page an image tied to the product itself rather than generic feature tiles.
