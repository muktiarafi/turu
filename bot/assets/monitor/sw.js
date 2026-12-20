// Shows this page's notifications where the browser needs a service worker for them (phones), and
// opens the page when one is clicked. It answers no request and keeps no file: the page always
// comes from Turu.

self.addEventListener("notificationclick", e => {
  e.notification.close();
  const { bot = null, url = "/" } = e.notification.data ?? {};
  e.waitUntil((async () => {
    const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    const page = pages.find(p => p.focused) ?? pages.find(p => p.visibilityState === "visible") ?? pages[0];
    if (!page) { await self.clients.openWindow(url); return; }
    page.postMessage({ bot });
    await page.focus();
  })());
});
