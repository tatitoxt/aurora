// Noctbeat Bridge — content script. Reads Media Session metadata (which
// YouTube Music, Spotify, SoundCloud, Apple Music and Tidal all publish)
// plus the <audio>/<video> element for position/duration, posts it to the
// app via the background worker, and executes transport commands the app
// sends back by clicking the site's own controls.

const SEND_MS = 1500;
// Near a track's end the heartbeat is too slow for time-critical commands:
// the end-of-track sleep timer pauses preemptively inside the final 800ms,
// and a queued toggle waiting for a 1.5s routine report would arrive after
// the provider already advanced. Poll fast only in that window.
const NEAR_END_MS = 3000;
const FAST_POLL_MS = 250;
const TAB_ID = crypto.randomUUID();
const browserRuntime = globalThis.browser?.runtime ?? globalThis.chrome?.runtime;
const host = location.hostname.replace(/^www\./, "");

const BUTTONS = {
  "music.youtube.com": {
    pp: "tp-yt-paper-icon-button.play-pause-button, #play-pause-button",
    next: ".next-button, tp-yt-paper-icon-button[title*='Next'], #next-button",
    prev: ".previous-button, tp-yt-paper-icon-button[title*='Previous'], #previous-button",
  },
  "youtube.com": {
    pp: ".ytp-play-button",
    next: ".ytp-next-button",
    prev: ".ytp-prev-button",
  },
  "open.spotify.com": {
    pp: '[data-testid="control-button-playpause"]',
    next: '[data-testid="control-button-skip-forward"]',
    prev: '[data-testid="control-button-skip-back"]',
  },
  "soundcloud.com": {
    pp: ".playControl",
    next: ".skipControl__next",
    prev: ".skipControl__previous",
  },
  "music.apple.com": {
    pp: '.web-chrome-playback-controls__main button[aria-label*="Play"], button.playback-button--play',
    next: 'button[aria-label*="Next"]',
    prev: 'button[aria-label*="Previous"]',
  },
  "listen.tidal.com": {
    pp: '[data-test="play"], [data-test="pause"]',
    next: '[data-test="next"]',
    prev: '[data-test="previous"]',
  },
};

let lastMediaEl = null;
let lastMediaEventAt = 0;

function mediaScore(el, now) {
  if (!el.isConnected) return -1;
  let score = 0;
  // What is audible right now always outranks preload/preview nodes. Muted
  // autoplay previews are still playback-like, but must not be able to steal
  // the timeline from an unmuted player merely because their events are newer.
  const playing = !el.paused && !el.ended;
  if (playing && !el.muted && el.volume > 0) score += 1000;
  else if (playing) score += 700;
  if (el === lastMediaEl && now - lastMediaEventAt < 10_000) score += 150;
  if (el.readyState >= 2) score += 50;
  if (el.currentTime > 0) score += 25;
  if (Number.isFinite(el.duration) && el.duration > 0) score += 10;
  // YouTube pages often keep hidden preview players around; when otherwise
  // tied, the visible main video is a better default than an offscreen node.
  // Music providers instead keep the real audio element offscreen, so size is
  // only a useful hint for YouTube.
  if (host.endsWith("youtube.com")) {
    const rect = el.getBoundingClientRect?.();
    if (rect && rect.width > 0 && rect.height > 0) score += 5;
    if (el.tagName === "VIDEO") score += 5;
  }
  return score;
}

function mediaEl() {
  const els = [...document.querySelectorAll("audio, video")];
  if (els.length < 2) return els[0] || null;
  const now = Date.now();
  return els.reduce((best, el) => (mediaScore(el, now) > mediaScore(best, now) ? el : best), els[0]);
}

// Media Session artwork is usually offered in several sizes; also rewrite
// host-specific URL sizing suffixes to pull the original/hi-res variant.
function hiResArt(src) {
  if (!src) return src;
  try {
    const u = new URL(src);
    // YouTube Music / Google: =w120-h120-l90-rj style suffix -> w1200.
    if (/(^|\.)googleusercontent\.com$/.test(u.hostname)) {
      return src.replace(/=w\d+(-h\d+)?[^/]*$/, "=w1200-h1200");
    }
    // SoundCloud: -large/-t300x300/-t500x500 -> -original (full-size upload).
    if (/(^|\.)sndcdn\.com$/.test(u.hostname)) {
      return src.replace(/-(large|t\d+x\d+|crop|original)\.(jpg|jpeg|png|webp)$/i, "-original.$2");
    }
    // Apple Music: /{w}x{h}bb.jpg -> 1200x1200.
    if (/(^|\.)mzstatic\.com$/.test(u.hostname)) {
      return src.replace(/\/\d+x\d+(bb|cc|sc)\.(jpg|jpeg|png|webp)/i, "/1200x1200$1.$2");
    }
    // Tidal: .../80x80.jpg, /320x320.jpg ... -> 1280x1280.
    if (/(^|\.)tidalh\.com$/.test(u.hostname) || /(^|\.)tidal\.com$/.test(u.hostname)) {
      return src.replace(/\/\d+x\d+\.(jpg|jpeg|png|webp)/i, "/1280x1280.$1");
    }
  } catch (e) { /* malformed URL: return as-is */ }
  return src;
}

function collect() {
  const m = navigator.mediaSession?.metadata;
  const el = mediaEl();
  const art = hiResArt((m?.artwork || []).slice(-1)[0]?.src || "");
  return {
    tabId: TAB_ID,
    provider: host,
    title: m?.title || "",
    artist: m?.artist || "",
    album: m?.album || "",
    artworkUrl: art,
    durationMs: el && isFinite(el.duration) ? Math.round(el.duration * 1000) : 0,
    positionMs: el ? Math.round(el.currentTime * 1000) : 0,
    playbackRate: el ? el.playbackRate : 1,
    playing: el ? !el.paused && !el.ended : false,
    progressing: el ? !el.paused && !el.ended && !el.seeking && el.readyState >= 3 : false,
    url: location.href,
  };
}

function click(sel) {
  const el = sel && document.querySelector(sel);
  if (el) el.click();
  return !!el;
}

function run(cmd) {
  const btns = BUTTONS[host] || {};
  const el = mediaEl();
  if (cmd === "play-pause") {
    if (!click(btns.pp) && el) (el.paused || el.ended) ? el.play() : el.pause();
  } else if (cmd === "next") {
    click(btns.next);
  } else if (cmd === "previous") {
    click(btns.prev);
  }
}

// Post every tick even when nothing changed: the reply is also the
// transport-command channel, so a paused tab must keep polling or desktop
// controls (resume/skip) would sit queued forever.
// "Search and play" from the app: open the provider's own search page in
// this tab and click play on the first track, so it plays with the user's
// account even when nothing was playing. SPA routes are tried first (no
// reload); otherwise the query survives a full navigation in sessionStorage.
const enc = encodeURIComponent;
const SEARCH = {
  "open.spotify.com": {
    url: (q) => `/search/${enc(q)}/tracks`,
    spa: true,
    play: [
      '[data-testid="tracklist-row"] [data-testid="play-button"]',
      '[data-testid="tracklist-row"] button[aria-label]',
    ],
    row: '[data-testid="tracklist-row"]',
  },
  "music.youtube.com": {
    url: (q) => `/search?q=${enc(q)}`,
    play: [
      "ytmusic-card-shelf-renderer ytmusic-play-button-renderer",
      "ytmusic-shelf-renderer ytmusic-play-button-renderer",
    ],
  },
  "youtube.com": {
    url: (q) => `/results?search_query=${enc(q)}`,
    play: ["ytd-video-renderer a#thumbnail"],
  },
  "soundcloud.com": {
    url: (q) => `/search/sounds?q=${enc(q)}`,
    spa: true,
    play: [".searchList__item .sc-button-play", ".soundList__item .sc-button-play"],
    // Signed-out tabs get an optional sign-in wall that holds playback.
    dismiss: [
      ".modal__closeButton",
      '.modal button[aria-label="Close"]',
      '.modal button[title="Close"]',
    ],
  },
  "music.apple.com": {
    url: (q) => `/${location.pathname.split("/")[1] || "us"}/search?term=${enc(q)}`,
    play: [
      '[data-testid="track-lockup"] [data-testid="play-button"]',
      '[data-testid="track-list-item"] button[aria-label*="Play"]',
      "button.play-button",
    ],
  },
  "listen.tidal.com": {
    url: (q) => `/search/tracks?q=${enc(q)}`,
    play: ['[data-test="tracklist-row"] [data-test="play-button"]', '[data-test="play-button"]'],
    row: '[data-test="tracklist-row"]',
  },
  amazon: {
    url: (q) => `/search/${enc(q)}`,
    play: [
      'music-image-row music-button[icon-name="play"]',
      'music-horizontal-item music-button[icon-name="play"]',
    ],
  },
};
const PENDING = "noctbeat.play";
// Amazon Music runs on regional hosts (music.amazon.de, .co.uk, ...).
const searchCfg = SEARCH[host] || (host.startsWith("music.amazon.") ? SEARCH.amazon : null);

function waitFor(sels, ms) {
  return new Promise((done) => {
    const t0 = Date.now();
    const iv = setInterval(() => {
      for (const sel of sels) {
        const el = document.querySelector(sel);
        if (el) {
          clearInterval(iv);
          return done(el);
        }
      }
      if (Date.now() - t0 > ms) {
        clearInterval(iv);
        done(null);
      }
    }, 250);
  });
}

async function clickFirst(cfg) {
  const el = await waitFor(cfg.play, 12000);
  if (el) {
    el.click();
    if (cfg.dismiss) void waitFor(cfg.dismiss, 5000).then((x) => x?.click());
    return true;
  }
  const row = cfg.row && document.querySelector(cfg.row);
  if (row) {
    row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    return true;
  }
  return false;
}

async function playQuery(q) {
  const cfg = searchCfg;
  if (!cfg) return;
  const path = cfg.url(q);
  if (cfg.spa) {
    history.pushState({}, "", path);
    dispatchEvent(new PopStateEvent("popstate", { state: {} }));
    if (await clickFirst(cfg)) return;
  }
  sessionStorage.setItem(PENDING, q);
  location.assign(path);
}

if (!globalThis.__NOCTBEAT_TEST__) {
  const pendingQ = sessionStorage.getItem(PENDING);
  if (pendingQ && searchCfg) {
    sessionStorage.removeItem(PENDING);
    void clickFirst(searchCfg);
  }
}

function sendNowPlaying(payload, done) {
  const msg = { type: "now-playing", payload };
  if (globalThis.browser?.runtime?.sendMessage) {
    browserRuntime.sendMessage(msg).then(done).catch(() => done(null));
    return;
  }
  browserRuntime.sendMessage(msg, (resp) => {
    void chrome.runtime.lastError;
    done(resp);
  });
}

function tick() {
  sendNowPlaying(collect(), (resp) => {
    (resp?.commands || []).forEach(run);
    if (resp?.play?.query) void playQuery(resp.play.query);
  });
}

function tickDelay(el) {
  if (
    el &&
    !el.paused &&
    !el.ended &&
    isFinite(el.duration) &&
    el.duration > 0 &&
    (el.duration - el.currentTime) * 1000 < NEAR_END_MS
  ) {
    return FAST_POLL_MS;
  }
  return SEND_MS;
}

function scheduleTick() {
  setTimeout(() => {
    try {
      tick();
    } finally {
      // Self-scheduling (not setInterval) so the cadence adapts to the
      // window; a throwing report must not kill the heartbeat chain.
      scheduleTick();
    }
  }, tickDelay(mediaEl()));
}

// State changes matter before the next 1.5s heartbeat: pause/seek/rate
// corrections keep the desktop timeline and lyrics aligned, while buffering
// tells the app not to trust forward extrapolation for long. Media events do
// not bubble, but capture listeners on the document still observe them.
let eventReportTimer = 0;
function reportPlaybackEvent(ev) {
  if (!(ev.target instanceof HTMLMediaElement)) return;
  if (ev.type !== "canplay") {
    lastMediaEl = ev.target;
    lastMediaEventAt = Date.now();
  }
  clearTimeout(eventReportTimer);
  eventReportTimer = setTimeout(() => {
    eventReportTimer = 0;
    if (!globalThis.__NOCTBEAT_TEST__) tick();
  }, 30);
}

if (!globalThis.__NOCTBEAT_TEST__) {
  for (const type of [
    "play",
    "playing",
    "pause",
    "seeking",
    "seeked",
    "ratechange",
    "waiting",
    "canplay",
    "ended",
  ]) {
    document.addEventListener(type, reportPlaybackEvent, true);
  }

  scheduleTick();
  tick();
}
