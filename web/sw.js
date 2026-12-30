// Two-tier Offline Service Worker for PR Mortar Calculator:
// - Tier 1 (SHELL_CACHE): precaches the app shell (.html, .js, .wasm, icons,
//   webmanifest) and caches packed_maps/manifest.json on demand.
// - Tier 2 (MAPS_CACHE): caches each .prmap and optional .prdsm / .prroad sidecar
//   on first open (cache-first thereafter), validating magic headers and size caps
//   before evicting prior cache entries.

const SHELL_CACHE = "pr-mortar-shell-v10";
const MAPS_CACHE = "pr-mortar-maps-v1";

// Must stay in sync with crates/pr-assets/src/{lib.rs,dsm.rs,roads.rs,provider.rs}.
const PRMAP_MAGIC = [0x50, 0x52, 0x4d, 0x41, 0x50, 0x01, 0x00, 0x00]; // "PRMAP\x01\0\0"
const PRDSM_MAGIC = [0x50, 0x52, 0x44, 0x53, 0x4d, 0x01, 0x00, 0x00]; // "PRDSM\x01\0\0"
const PRROAD_MAGIC = [0x50, 0x52, 0x52, 0x4f, 0x41, 0x44, 0x01, 0x00]; // "PRROAD\x01\0"
const MAX_PRMAP_BYTES = 64 * 1024 * 1024;
const MAX_PRDSM_BYTES = 16 * 1024 * 1024;
const MAX_PRROAD_BYTES = 16 * 1024 * 1024;

const MAP_ASSET_SPECS = {
  prmap: { magic: PRMAP_MAGIC, maxBytes: MAX_PRMAP_BYTES },
  prdsm: { magic: PRDSM_MAGIC, maxBytes: MAX_PRDSM_BYTES },
  prroad: { magic: PRROAD_MAGIC, maxBytes: MAX_PRROAD_BYTES },
};

function resolveMapAssetKind(pathname) {
  if (pathname.endsWith(".prmap")) return "prmap";
  if (pathname.endsWith(".prdsm")) return "prdsm";
  if (pathname.endsWith(".prroad")) return "prroad";
  return null;
}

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

function hasMagic(bytes, magic) {
  if (bytes.byteLength < magic.length) return false;
  for (let i = 0; i < magic.length; i += 1) {
    if (bytes[i] !== magic[i]) return false;
  }
  return true;
}

async function readBodyCapped(response, maxBytes) {
  if (response.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks = [];
    let total = 0;
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (!value) continue;
        const chunk =
          value instanceof Uint8Array
            ? value
            : new Uint8Array(value.buffer, value.byteOffset || 0, value.byteLength);
        total += chunk.byteLength;
        if (total > maxBytes) {
          await reader.cancel().catch(() => {});
          return null;
        }
        chunks.push(chunk);
      }
    } catch (_) {
      await reader.cancel().catch(() => {});
      return null;
    }
    const merged = new Uint8Array(total);
    let offset = 0;
    for (const chunk of chunks) {
      merged.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return merged;
  }
  const ab = await response.arrayBuffer();
  if (ab.byteLength > maxBytes) return null;
  return new Uint8Array(ab);
}

async function validateMapAssetResponse(copy, assetKind) {
  const spec = MAP_ASSET_SPECS[assetKind];
  if (!spec) return null;
  if (copy.status !== 200 || copy.type !== "basic") return null;
  const contentType = (copy.headers.get("content-type") || "").toLowerCase();
  if (contentType.includes("text/html")) return null;

  const { maxBytes, magic: expectedMagic } = spec;
  const lenHeader = copy.headers.get("content-length");
  if (lenHeader !== null && lenHeader.trim() !== "") {
    const declared = Number(lenHeader);
    if (Number.isFinite(declared) && declared > maxBytes) return null;
  }

  const buf = await readBodyCapped(copy, maxBytes);
  if (!buf || buf.byteLength < 8 || buf.byteLength > maxBytes) return null;

  if (!hasMagic(buf, expectedMagic)) return null;

  // Strip content-encoding and set exact decoded content-length so compressed
  // origins are never double-decoded when served back from CacheStorage.
  const headers = new Headers(copy.headers);
  headers.delete("content-encoding");
  headers.set("content-length", String(buf.byteLength));
  return new Response(buf, {
    status: copy.status,
    statusText: copy.statusText,
    headers,
  });
}

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;

  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;

  // Tier 2: .prmap archives & .prdsm / .prroad sidecars — cache-first on demand,
  // validated against magic/size caps before evicting prior cache entries.
  const assetKind = resolveMapAssetKind(url.pathname);
  if (assetKind) {
    event.respondWith(
      caches.open(MAPS_CACHE).then(async (cache) => {
        const cached = await cache.match(request);
        if (cached) return cached;
        try {
          const rawResponse = await fetch(request);
          const response = stripOfflineLegacy(rawResponse);
          if (response.status === 200 && response.type === "basic") {
            const copy = response.clone();
            event.waitUntil(
              (async () => {
                const validated = await validateMapAssetResponse(copy, assetKind);
                if (!validated) return;
                // Evict superseded versioned/unversioned entries only after validation passes.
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
                await cache.put(request, validated);
              })().catch(() => {})
            );
          }
          return response;
        } catch (_) {
          // Offline fallback for pre-upgrade unversioned cached `.prmap` / `.prdsm` / `.prroad` entries.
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
