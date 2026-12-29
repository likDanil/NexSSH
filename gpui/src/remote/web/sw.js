// Notification clicks only. Never cache a private response.
self.addEventListener('notificationclick', event => {
  event.notification.close()
  event.waitUntil(clients.matchAll({ type: 'window', includeUncontrolled: true }).then(windows =>
    windows.length ? windows[0].focus() : clients.openWindow('/')))
})
