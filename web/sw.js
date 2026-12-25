// Two-tier Offline Service Worker for PR Mortar Calculator:
// - Tier 1 (SHELL_CACHE): precaches the app shell (.html, .js, .wasm, icons,
//   webmanifest) and caches packed_maps/manifest.json on demand.
// - Tier 2 (MAPS_CACHE): caches each .prmap file on first open (cache-first
//   thereafter), avoiding a 92.75 MB upfront download on mobile devices.

const SHELL_CACHE = "pr-mortar-shell-v6";
const MAPS_CACHE = "pr-mortar-maps-v1";

const SHELL_ASSETS = [
  "./",
  "./index.html",
  "./pr-mortar.js",
  "./pr-mortar_bg.wasm",
  "./manifest.webmanifest",
  "./favicon.ico",
  "./icon-192.png",
  "./icon-512.png",
  "./apple-touch-icon.png",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(SHELL_CACHE)
      .then((cache) =>
        Promise.all(
          SHELL_ASSETS.map((asset) =>
            cache.add(new Request(asset, { cache: "reload" }))
          )
        ).then(() =>
          // Best-effort precache of the map catalog so first-install offline
          // launches have the map list without failing mapless local shells.
          cache
            .add(new Request("./packed_maps/manifest.json", { cache: "reload" }))
            .catch(() => {})
        )
      )
      .then(() => self.skipWaiting())
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((key) => key !== SHELL_CACHE && key !== MAPS_CACHE)
            .map((key) => caches.delete(key))
        )
      )
      .then(() => self.clients.claim())
  );
});

const SHELL_CORE_ASSETS = [
  "./index.html",
  "./pr-mortar.js",
  "./pr-mortar_bg.wasm",
];
const SHELL_CORE_PATHS = new Set(
  SHELL_CORE_ASSETS.map((p) => new URL(p, self.location.href).pathname)
);

function tagOfflineLegacy(cached) {
  const headers = new Headers(cached.headers);
  headers.set("X-PR-Offline-Legacy", "1");
  return new Response(cached.body, {
    status: cached.status,
    statusText: cached.statusText,
    headers,
  });
}

function stripOfflineLegacy(response) {
  if (!response.headers.has("X-PR-Offline-Legacy")) {
    return response;
  }
  const headers = new Headers(response.headers);
  headers.delete("X-PR-Offline-Legacy");
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers,
  });
}

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;

  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;

  // Tier 2: .prmap archives — cache-first on demand, persisted across shell updates.
  if (url.pathname.endsWith(".prmap")) {
    event.respondWith(
      caches.open(MAPS_CACHE).then(async (cache) => {
        const cached = await cache.match(request);
        if (cached) return cached;
        try {
          const rawResponse = await fetch(request);
          const response = stripOfflineLegacy(rawResponse);
          if (response.ok && response.type === "basic") {
            const copy = response.clone();
            event.waitUntil(
              (async () => {
                // Evict superseded versioned/unversioned entries for the same map path.
                const keys = await cache.keys();
                await Promise.all(
                  keys
                    .filter((k) => {
                      try {
                        return new URL(k.url).pathname === url.pathname && k.url !== request.url;
                      } catch (_) {
                        return false;
                      }
                    })
                    .map((k) => cache.delete(k))
                );
                await cache.put(request, copy);
              })().catch(() => {})
            );
          }
          return response;
        } catch (_) {
          // Offline fallback for pre-upgrade unversioned cached `.prmap` entries.
          const legacy = await cache.match(request, { ignoreSearch: true });
          if (legacy) return tagOfflineLegacy(legacy);
          return new Response("Map offline and not cached", { status: 503 });
        }
      })
    );
    return;
  }

  // Tier 1 navigation: fetch core trio (HTML + JS + WASM) together and commit
  // both `./` and `./index.html` atomically so SRI hashes never skew offline.
  if (request.mode === "navigate") {
    event.respondWith(
      caches.open(SHELL_CACHE).then(async (cache) => {
        try {
          const fetched = await Promise.all(
            SHELL_CORE_ASSETS.map(async (asset) => {
              const resp = await fetch(asset, { cache: "no-store" });
              if (!resp.ok || resp.type !== "basic") {
                throw new Error(`shell asset ${asset} failed: ${resp.status}`);
              }
              return [asset, resp];
            })
          );
          const htmlResp = fetched[0][1];
          const htmlForClient = htmlResp.clone();
          const htmlForRoot = htmlResp.clone();
          await Promise.all([
            cache.put("./", htmlForRoot),
            ...fetched.map(([asset, resp]) => cache.put(asset, resp)),
          ]).catch(() => {});
          return htmlForClient;
        } catch (_) {
          const cached =
            (await cache.match("./index.html", { ignoreSearch: true })) ||
            (await cache.match(request, { ignoreSearch: true }));
          if (cached) return cached;
          return new Response("Offline and not cached", { status: 503 });
        }
      })
    );
    return;
  }

  // Tier 1: Remaining app shell assets + manifest.json — network-first with cache fallback.
  // Core shell assets bypass the HTTP cache so fresh HTML never pairs with max-age-cached JS/WASM.
  const fetchOpts = SHELL_CORE_PATHS.has(url.pathname) ? { cache: "no-store" } : undefined;
  event.respondWith(
    caches.open(SHELL_CACHE).then(async (cache) => {
      try {
        const response = await fetch(request, fetchOpts);
        if (response.ok && response.type === "basic") {
          const copy = response.clone();
          event.waitUntil(cache.put(request, copy).catch(() => {}));
        }
        return response;
      } catch (_) {
        const cached = await cache.match(request);
        if (cached) return cached;
        return new Response("Offline and not cached", { status: 503 });
      }
    })
  );
});
