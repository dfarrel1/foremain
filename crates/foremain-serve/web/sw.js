// foremAIn phone page service worker (design 11.2): keeps the app shell for
// offline use. API responses are never cached here; the page keeps its own
// last state and shows its age.
"use strict";

const SHELL = "foremain-shell-v1";
const FILES = ["/", "/app.js", "/app.css", "/manifest.webmanifest", "/icon.svg"];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(SHELL).then((c) => c.addAll(FILES)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== SHELL).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (e) => {
  const url = new URL(e.request.url);
  if (e.request.method !== "GET" || url.origin !== self.location.origin || url.pathname.startsWith("/api/")) return;
  // Network first, so an updated binary's shell is used at once; the cache
  // only when offline.
  e.respondWith(
    fetch(e.request)
      .then((r) => {
        if (r.ok && FILES.includes(url.pathname)) {
          const copy = r.clone();
          caches.open(SHELL).then((c) => c.put(e.request, copy));
        }
        return r;
      })
      .catch(() => caches.match(url.pathname === "" ? "/" : url.pathname))
  );
});
