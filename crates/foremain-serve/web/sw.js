// foremAIn phone page service worker (design 11.2, 11.4): keeps the app
// shell for offline use and shows Web Push notifications. API responses are
// never cached here; the page keeps its own last state and shows its age.
"use strict";

const SHELL = "foremain-shell-v5";
const FILES = ["/", "/app.js", "/app.css", "/manifest.webmanifest", "/icon.svg", "/icon-180.png", "/icon-192.png", "/icon-512.png"];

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

// The payload is {title, body, url}, encrypted by serve for this browser only.
self.addEventListener("push", (e) => {
  const m = e.data ? e.data.json() : { title: "foremAIn", body: "new ask", url: "/" };
  e.waitUntil(self.registration.showNotification(m.title, { body: m.body, data: m.url, tag: m.url, icon: "/icon-192.png" }));
});

self.addEventListener("notificationclick", (e) => {
  e.notification.close();
  e.waitUntil(self.clients.openWindow(e.notification.data || "/"));
});
