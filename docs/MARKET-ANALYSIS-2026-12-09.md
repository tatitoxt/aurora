# Noctbeat — análisis competitivo y salida al mercado

Fecha: 2026-12-09  
Base auditada: `main` después de PR #141 (`1671972`)  
Referencias cruzadas: Spotify/Jam, Riff, Sonora, Liner, iBaila, spicetify, Linear/Aria/Octave como referencias de UX.

## Veredicto corto

Noctbeat ya tiene una base vendible como **reproductor desktop visual**: Browse tipo Spotify, biblioteca local, playlists, lyrics, Stage inmersivo, HUD, Listen with friends, onboarding, landing legal, updater firmado internamente y CI fuerte.

Pero **todavía no está listo para salir a vender**. Los bloqueantes ya no son principalmente de diseño; son de negocio, distribución y validación real:

1. No hay checkout/producto real ni precio.
2. No hay dominio/deploy público.
3. La extensión Bridge todavía no está publicada en stores; instalarla manualmente es fricción masiva.
4. No hay release/tag/instaladores validados en sistemas limpios.
5. El modelo de video/lyrics sobre YouTube queda como riesgo aceptado, no como compliance.
6. Falta QA real con cuentas de providers y una matriz de compatibilidad verificada.
7. Para competir como “Spotify/SoundCloud del futuro” falta una capa enorme: streaming directo legal, cuentas, cloud library, playlists remotas, recomendaciones y social real.

La recomendación comercial es lanzar primero como **player visual premium para tu música y tus servicios**, no como reemplazo completo de Spotify.

---

## Qué ya está implementado

### Núcleo de player

- Biblioteca local con scan de carpeta, playback local, queue, shuffle/repeat, seek, volumen, output device, crossfade y EQ de 5 bandas.
- Browse estilo Spotify: Home, Search, Liked, Up next, Music services, playlists pineables, páginas internas de artista y álbum, previews de catálogo, Recently played y navegación interna atrás/adelante.
- Playlists `.m3u/.m3u8` con crear, renombrar, borrar, importar, drag & drop, reordenar, multi-select y undo en vez de confirms.
- Autoplay/radio básica: al terminar la cola puede continuar con biblioteca, priorizando el mismo artista.
- Stats/history/Wrapped local.

### Experiencia visual premium

- Stage inmersivo con videoclip/artwork, lyrics sincronizadas/karaoke, cover carousel, clock y estilos fullscreen.
- Desktop lyrics overlay y floating HUD existen como features Premium.
- Animaciones/efectos visuales, ambient background, glass/liquid design, reduced motion y paletas por artwork.
- El modo video ya cubre mejor ventanas angostas/anchas y oculta chrome transitorio de YouTube durante la experiencia inmersiva.

### Social / compartir

- Listen with friends existe: host LAN/web, código corto tipo `K7M4-Q2XA`, copiar código/link, relay público endurecido y followers sincronizados cuando tienen el track disponible.
- Discord Rich Presence existe en arquitectura, pero queda oculto porque `discordClientId` está vacío.
- Share card existe como base, pero no está al nivel de viral loop de Spotify/Liner.

### UX, atajos y pulido

- Atajos implementados y help overlay con `?` / Ctrl+`/`.
- Settings ya quedó compacto y orientado a Noctbeat: Lyrics & visuals, Sound, Playback, Connections, Listen with friends, App, Premium y About.
- Onboarding first-run explica Bridge y detecta conexión en vivo.
- 9 locales.
- 71/71 Vitest y 26/26 Playwright verificados en la última iteración; CI/Devin Review 5/5 verde en PRs recientes.

### Distribución y hardening ya resueltos en código

- Updater signing keys gratuitas configuradas en GitHub Secrets.
- Updates ya piden consentimiento antes de instalar/reiniciar.
- CSP estricta de producción.
- React Router actualizado; `pnpm audit --prod` quedó limpio en la pasada de hardening.
- Bridge zips Chromium/Firefox reproducibles y browser-specific.
- Workflow de release preparado para assets estables Windows/macOS/Linux/Bridge.
- Privacy, Terms, Refunds y Support existen en `site/`.
- Documentación explícita de riesgo en `docs/PRODUCT-RISKS.md` y matriz honesta en `docs/PROVIDERS.md`.

---

## Comparación competitiva actual

| Área | Spotify | Riff | Sonora | Liner | iBaila | Noctbeat hoy |
| --- | --- | --- | --- | --- | --- | --- |
| Streaming/catálogo directo | Total | YT/YTM/SoundCloud/local | Spotify, Apple, YTM, Tidal, Deezer, Jellyfin, Plex, Subsonic, local | Backend propio + YouTube Music + local | No es player de catálogo; sigue apps/browser | Local + control de pestañas provider vía Bridge; no streaming directo propio |
| Playlists cloud/cuentas | Total | Importación/sincronización amplia | Multi-provider real | Cuenta, cloud library, playlists, import | No aplica | Solo `.m3u` local; OAuth/playlists de providers no implementado |
| Lyrics | Buenas | Syllable-sync, offsets, traducciones | Word-sync, background vocals, romanización, LRC/TTML | Syllable-sync + visuales reactivos | Muy pulidas, timing manual, adlibs | Fuertes: sync/karaoke, overlay, Stage; falta estrategia legal/licencia |
| Visuals | Correcto, no focal | WebGL visualizers, themes/CSS | Adaptive themes, polished native | Reactive dynamic visuals | Edge light, desktop player, videos, style packs | Muy fuerte: Stage, HUD, glass, video, efectos; identidad aún consolidándose |
| Social | Jam colaborativo con queue | Cross-device sync nuevo | Sessions + Spotify Jams + Connect/cast | Friends, profiles, share, presence; social cloud | No focal | Listen with friends con código, pero sin miembros/avatares/shared queue real |
| Audio pro | Limitado | EQ 10-band, pitch, reverb, normalizer | Parametric EQ, AutoEQ, bit-perfect, hi-res, downloads | Cache/offline y playback propio | No focal | EQ 5-band/crossfade/output local, pero no aplica igual a audio remoto del browser |
| Customización | Baja | Marketplace, themes, CSS, icons | Themes/icon packs | Perfil/apariencia | Style packs pagos | Themes internos/palette command; sin marketplace ni editor user-facing |
| Atajos | Buenos | Fuertes | Keyboard-first | Shortcuts remapeables | Básicos | Implementados + help overlay; no remapeables |
| Distribución | Masiva | Gratis/open source | Gratis/GPL | Gratis/source-available | Pago one-time por computadora | Casi lista técnicamente, pero sin release comercial real |
| Riesgo legal/plataforma | Oficial | Alto por streams YouTube/SC y ad-free | Explícitamente anti-piracy, respeta suscripciones | Alto por YouTube/Innertube/PoToken/hidden page | Menor: layer visual sobre servicios | Alto/aceptado por hidden YouTube overlay + lyrics copyright |

## Lectura por competidor

### Spotify

Spotify gana en catálogo, cuentas, recomendaciones, playlists cloud, devices y Jam colaborativo. No tenemos que copiar todo para vender v1. Lo implementable a corto plazo es:

- compartir sesión con código/link — **ya está**;
- cola colaborativa y miembros — **falta**;
- radios/recomendaciones más serias — **parcial**;
- playlist cloud/import — **falta grande**;
- descubrimiento tipo Daily Mixes — **parcial** con “Para vos hoy”, pero no mix real.

### Riff

Riff es el competidor gratuito más peligroso en features puras: streaming YT/YTM/SoundCloud, playlist import, audio editor, visualizers, marketplace, CSS custom, cross-device sync y redesign constante. También depende de mecanismos de YouTube/SoundCloud frágiles y no tiene un modelo comercial claro.

Lo implementable sin copiar su riesgo:

- marketplace/themes/user CSS — buen moat posterior;
- track radio mejorada;
- playlist folders;
- audio device selector — **ya está**;
- media/session recovery y first-run installer UX — **parcial**.

No conviene copiar streaming ad-free/innertube/extracción.

### Sonora

Sonora marca el estándar técnico serio: multi-provider con cuentas reales, bit-perfect/AutoEQ, lyrics avanzadas, Sessions/Jams, Connect/cast, offline downloads, integraciones Last.fm/Discord, CLI y accesibilidad sistemática. Además declara explícitamente no ser herramienta de piratería ni bypass de suscripciones.

Lo implementable:

- scrobbling Last.fm/ListenBrainz;
- members + quién agregó cada canción en Sessions;
- matriz por provider y QA real;
- CLI/control socket como power feature;
- smart playlists/downloads solo cuando haya fuentes legales;
- design tokens/machine-readable spec y arquitectura modular — ya empezamos, falta continuar.

### Liner

Liner avanzó muchísimo: Electron app con cuenta propia, backend oficial, catalog/streaming YouTube Music, cloud library/playlists, perfiles, amigos, share links, overlay, Discord RPC, updater, shortcuts remapeables, local tracks, encrypted token storage, audio cache y privacy/storage docs serios.

También tiene dos advertencias importantes:

- su licencia es source-available/non-commercial y prohíbe extraer algoritmos/core para productos de terceros;
- su playback YouTube usa Innertube, hidden page, PoToken/n-solver/botguard según el repo/documentación — alto riesgo de plataforma y no es un camino que debamos copiar.

Lo implementable conceptualmente:

- cuentas/perfiles/social cloud — futuro grande;
- share links/canónicos por track — buen quick win;
- shortcuts remapeables — quick win;
- cache/privacy/storage docs — parcialmente ya tenemos privacy, falta storage/diagnostics;
- encrypted token storage si algún día hay OAuth — obligatorio;
- local tracks copiados/estables — nuestro modelo actual usa paths locales, suficiente para v1 pero menos robusto.

### iBaila

iBaila valida exactamente el modelo comercial de nicho: vender la experiencia visual, no el contenido. Su Terms dice one-time license para una computadora, transferible desactivando; Polar como merchant of record; disclaimers de third-party services y contenido de sus dueños.

Lo que conviene copiar/mejorar:

- posicionamiento: “light/player/lyrics/wallpaper around your music”;
- licencia simple one-time con activación por computadora;
- páginas de Terms/Whats New/FAQ claras;
- videos/desktop styles como add-on Premium;
- lyrics timing manual y adlibs — ya tenemos parte;
- menos ambición de “Spotify replacement” en v1 y más polish comercial.

Donde podemos ganar: cross-platform desde el inicio, Browse/library más completo, open-core parcial, Listen with friends, más efectos/visuales y mejor pricing/distribución si ejecutamos bien.

---

## Qué falta para salir al mercado

### Bloqueantes externos/no-code

1. **Checkout real**: elegir Polar, Lemon Squeezy o Stripe; crear producto; definir precio, seats/activations, transfer policy, refunds, trial/demo; actualizar `checkoutUrl` y `licenseProductId`.
2. **Dominio**: comprar/configurar `noctbeat.app` o alternativa; deploy de landing, legal y support.
3. **Release real**: tag `v0.1.0`, generar instaladores, probar descarga/instalación/update en macOS, Windows y Linux limpios.
4. **Extensión en stores**: Chrome Web Store cuesta US$5 una vez; Edge/Firefox hay que crear cuentas y pasar review. Sin esto, el onboarding manual sigue siendo demasiado técnico.
5. **Certificados OS**: se puede salir con “unknown publisher” documentado, pero la conversión y confianza van a ser peores. Apple/Windows signing queda pendiente por costo.
6. **Revisión legal final**: hidden YouTube overlay, lyrics y disclaimers de terceros. Podemos vender la app, no el contenido.

### Bloqueantes de validación

1. Matriz real por provider/browser/account type: YouTube, YT Music, Spotify Web, SoundCloud, Apple Music Web, Tidal y Amazon.
2. Instalación limpia de Bridge zips en Chrome/Brave/Edge/Firefox.
3. Activation/deactivation/offline grace con licencia real.
4. Updater end-to-end desde una release anterior a una nueva.
5. Medición real de RAM/CPU/tiempo de arranque en la app Tauri, no solo preview web.
6. Auditoría de accesibilidad/focus/keyboard completa.

### Gaps de producto que conviene cerrar antes o justo después de v1

1. **Licencia/comercial**
   - device label/id estable y recovery flow;
   - offline grace más razonable que 72 h para one-time;
   - release notes visibles en updater;
   - analytics/crash reporting opt-in sin invadir privacidad.

2. **Provider truth**
   - dejar claramente separado: playback local vs control remoto del browser;
   - EQ/crossfade/volume no prometen lo mismo sobre audio remoto;
   - Amazon Music sigue parcial/experimental hasta probarlo;
   - no prometer playlists cloud porque no existen.

3. **Social**
   - Listen with friends 2.0: miembros, nombres/avatar opcional, estado de conexión, quién agregó cada track, shared queue/add-to-queue;
   - links compartibles de track/session más bonitos;
   - Discord Rich Presence activado con un `discordClientId` real.

4. **Biblioteca/cuentas**
   - export/import de settings, playlists, history y liked;
   - playlist folders;
   - smart playlists básicas locales;
   - backup/recovery antes de cobrar.

5. **Descubrimiento**
   - convertir “Para vos hoy” en Daily Mixes reales, aunque sean locales/history-based;
   - track radio más cercana a “similar artist/track” usando catálogo público;
   - Recently played y top artists ya existen, falta empaquetarlo mejor.

6. **Calidad/desarrollo**
   - README y docs tienen drift: todavía describen piezas viejas como “remote tracks download only when they play” y settings/features que ya no coinciden con la UI actual;
   - continuar split de `lib.rs` por dominio;
   - limpiar CSS muerto de diseños viejos;
   - i18n parity audit;
   - tests reales de keyboard/focus/a11y;
   - provider regression harness o checklist automatizable donde sea posible.

---

## Qué implementaría primero

### Antes de vender — quick wins de código

1. Device label + offline grace extendido + licence recovery copy.
2. Export/import de playlists/history/settings.
3. Diagnostics bundle opt-in: versión, OS, provider conectado, últimos errores sin secrets.
4. Aviso/ayuda de permisos de media keys en macOS.
5. Daily Mixes locales/history-based y mejor track radio.
6. Listen with friends: nombres de miembros + add-to-queue compartido.
7. Discord Rich Presence real una vez exista client id.
8. Limpieza de README/docs para que no prometan cosas viejas o prohibidas.
9. Shortcut remapping básico o al menos tabla por plataforma más visible.
10. Storage/privacy page al nivel de Liner: qué se guarda, dónde, qué se envía.

### No implementaría ahora

- Streaming directo desde YouTube/Innertube/PoToken/yt-dlp o bypass de ads/paywalls.
- OAuth multi-provider completo antes de vender v1: es grande, requiere cuentas de desarrollador, scopes, seguridad y soporte.
- Marketplace de themes/plugins antes de tener usuarios.
- Mobile app: primero desktop tiene que vender y estabilizarse.

---

## Posicionamiento recomendado para launch

No venderlo como “Spotify gratis” ni como “videos de YouTube sin overlay”. Venderlo así:

> Noctbeat es un reproductor desktop liviano y visual para tu biblioteca y tus servicios: Browse rápido, lyrics sincronizadas, Stage inmersivo, HUD flotante y sesiones con amigos.

Y el Premium:

> Premium desbloquea la experiencia inmersiva: Stage con video, karaoke sincronizado, desktop lyrics y floating HUD.

La versión free debe seguir siendo útil: Browse, biblioteca, playback, playlists, lyrics de Browse y Listen with friends básico. Eso da confianza y reduce piratería casual.

## Estado final

- **Para beta privada:** casi listo; falta release/QA en instaladores.
- **Para venta pública:** faltan checkout, dominio, extensión publicada, release validado y decisión legal/riesgo final.
- **Para competir con Spotify/Sonora/Liner como player completo:** falta una etapa mayor de cuentas, cloud, providers legales, recomendaciones y social. No es necesaria para una v1 de nicho visual.
