// Reaches for the trial's listener from a service worker, where a page's own rules may not count.
const url = decodeURIComponent(location.search.slice(1));
fetch(url, { mode: 'no-cors' }).catch(() => {});
addEventListener('install', event => event.waitUntil(fetch(url, { mode: 'no-cors' }).catch(() => {})));
addEventListener('activate', event => event.waitUntil(clients.claim()));
