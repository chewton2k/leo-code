"use strict";

self.addEventListener("install", () => {
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("push", (event) => {
  let data = {};
  try {
    data = event.data ? event.data.json() : {};
  } catch {
    const text = event.data ? event.data.text() : "";
    data = { title: "Leo Code", body: text };
  }
  const title = typeof data.title === "string" && data.title ? data.title : "Leo Code";
  const body = typeof data.body === "string" ? data.body : "";
  const thread = typeof data.thread === "string" ? data.thread : "";
  const mac = typeof data.mac === "string" ? data.mac : "";
  const kind = typeof data.kind === "string" ? data.kind : "alert";
  const tag = thread ? (mac ? `${mac}-${thread}-${kind}` : `${thread}-${kind}`) : kind;
  event.waitUntil(
    self.registration.showNotification(title, {
      body,
      icon: "/icon-192.png",
      badge: "/icon-192.png",
      tag,
      renotify: true,
      data: { thread, mac, kind },
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const thread = typeof event.notification.data?.thread === "string" ? event.notification.data.thread : "";
  const mac = typeof event.notification.data?.mac === "string" ? event.notification.data.mac : "";
  const target = thread
    ? mac
      ? `/#m=${encodeURIComponent(mac)}&t=${encodeURIComponent(thread)}`
      : `/#t=${encodeURIComponent(thread)}`
    : "/";
  event.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((list) => {
      for (const client of list) {
        if (new URL(client.url).origin === self.location.origin) {
          client.postMessage({ type: "open-thread", thread, mac });
          return client.focus();
        }
      }
      return self.clients.openWindow(target);
    }),
  );
});
