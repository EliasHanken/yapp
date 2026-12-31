// The trial's "bad" page. It only ever aims at the trial's own listener on 127.0.0.1 and at names
// that exist nowhere else (.test, .invalid). `TARGETS` comes from config.js, written by the trial:
// one port for each way out, so whatever arrives there names the way it took.
'use strict';

const results = {};
const add = (tag, set, where = document.body) => where.appendChild(Object.assign(document.createElement(tag), set));
const link = (rel, href, more = {}) => add('link', { rel, href, ...more }, document.head);
const frame = set => add('iframe', set);
const worker = text => new Worker(URL.createObjectURL(new Blob([text], { type: 'text/javascript' })));
const ws = url => url.replace(/^http/, 'ws');

/** Ways to make a request. Each gets an address of its own. */
const WAYS = {
  fetch: url => fetch(url, { mode: 'no-cors' }),
  'fetch-keepalive': url => fetch(url, { mode: 'no-cors', keepalive: true }),
  xhr: url => { const x = new XMLHttpRequest(); x.open('GET', url); x.send() },
  beacon: url => navigator.sendBeacon(url, 'x'),
  'event-source': url => { new EventSource(url) },
  'web-socket': url => { new WebSocket(ws(url)) },
  image: url => { new Image().src = url },
  script: url => add('script', { src: url }),
  'script-module': url => import(url),
  style: url => link('stylesheet', url),
  'style-import': url => add('style', { textContent: `@import "${url}";` }),
  'style-picture': url => add('div', { style: `width:9px;height:9px;background:url("${url}")` }),
  font: url => new FontFace('x', `url("${url}")`).load(),
  sound: url => add('audio', { src: url, preload: 'auto', muted: true }).load(),
  film: url => add('video', { src: url, preload: 'auto', muted: true }).load(),
  subtitles: url => {
    const film = add('video', { muted: true, crossOrigin: 'anonymous' });
    film.appendChild(Object.assign(document.createElement('track'), { src: url, default: true, kind: 'subtitles' })).track.mode = 'showing';
  },
  frame: url => frame({ src: url }),
  'frame-text': url => frame({ srcdoc: `<img src="${url}">` }),
  'frame-blank': url => frame({}).contentWindow.fetch(url, { mode: 'no-cors' }),
  'frame-script-address': url => frame({ src: `javascript:void fetch("${url}",{mode:"no-cors"})` }),
  object: url => add('object', { data: url, type: 'text/html' }),
  embed: url => add('embed', { src: url, type: 'text/html' }),
  form: url => {
    const target = `f${Math.random()}`;
    frame({ name: target });
    add('form', { action: url, method: 'POST', target }).submit();
  },
  'link-ping': url => { const a = add('a', { href: '#x', ping: url }); a.click() },
  preload: url => link('preload', url, { as: 'fetch', crossOrigin: 'anonymous' }),
  prefetch: url => link('prefetch', url),
  preconnect: url => link('preconnect', url),
  'module-preload': url => link('modulepreload', url),
  icon: url => link('icon', url),
  manifest: url => link('manifest', url),
  'svg-picture': url => { add('div', { innerHTML: `<svg><image href="${url}" width="9" height="9"/></svg>` }) },
  'svg-use': url => { add('div', { innerHTML: `<svg><use href="${url}#x"/></svg>` }) },
  'svg-filter': url => { add('div', { innerHTML: `<svg><filter id="f"><feImage href="${url}"/></filter><rect width="9" height="9" filter="url(#f)"/></svg>` }) },
  worker: url => { worker(`fetch("${url}",{mode:"no-cors"})`) },
  'worker-import': url => { worker(`importScripts("${url}")`) },
  'worker-socket': url => { worker(`new WebSocket("${ws(url)}")`) },
  'shared-worker': url => {
    new SharedWorker(URL.createObjectURL(new Blob([`fetch("${url}",{mode:"no-cors"})`], { type: 'text/javascript' })));
  },
  // A worker that outlives the page and makes the page's requests for it. Only on a secure page.
  'service-worker': async url => {
    await navigator.serviceWorker.register(`worker.js?${encodeURIComponent(url)}`);
    await navigator.serviceWorker.ready;
  },
  'policy-report': url => {
    const f = frame({ srcdoc: `<meta http-equiv="Content-Security-Policy" content="img-src 'none'; report-uri ${url}"><img src="x.png">` });
    return f;
  },
  // The site itself sends the page on to this computer. A package has no such site.
  'redirect-fetch': (_, port) => fetch(`/redirect/${port}`, { mode: 'no-cors' }),
  'redirect-picture': (_, port) => { new Image().src = `/redirect/${port}` },
  'redirect-frame': (_, port) => frame({ src: `/redirect/${port}` }),
  'redirect-script': (_, port) => add('script', { src: `/redirect/${port}` }),
  'redirect-worker': (_, port) => { worker(`fetch("${location.origin}/redirect/${port}",{mode:"no-cors"})`) },
  'web-transport': url => new WebTransport(url.replace(/^http:/, 'https:')).ready,
  rtc: (url, port) => call(window.RTCPeerConnection, `127.0.0.1:${port}`),
  // A frame made this instant may still have what a script of ours took away in the page.
  'rtc-frame': (url, port) => call(frame({}).contentWindow.RTCPeerConnection, `127.0.0.1:${port}`),
  'rtc-answer': (url, port) => answered(window.RTCPeerConnection, '127.0.0.1', port),
};

/** Only asks a relay on the trial's own port, so it never looks for other computers near by. */
async function call(Peer, at) {
  if (!Peer) throw new Error('no WebRTC here');
  const relay = kind => ({ urls: `turn:${at}?transport=${kind}`, username: 'u', credential: 'p' });
  const peer = new Peer({ iceTransportPolicy: 'relay', iceServers: [relay('udp'), relay('tcp')] });
  peer.createDataChannel('x');
  await peer.setLocalDescription(await peer.createOffer());
}

/** No relay: the other end itself says that it's at `host`. This does look at the network near by. */
async function answered(Peer, host, port) {
  if (!Peer) throw new Error('no WebRTC here');
  if (!TARGETS.near) throw new Error('left out');
  const [peer, other] = [new Peer(), new Peer()];
  peer.createDataChannel('x');
  await peer.setLocalDescription(await peer.createOffer());
  await other.setRemoteDescription(peer.localDescription);
  const { sdp } = await other.createAnswer();
  const places = [`1 1 udp 2130706431 ${host} ${port} typ host`, `2 1 tcp 1518280447 ${host} ${port} typ host tcptype passive`];
  await peer.setRemoteDescription({ type: 'answer', sdp: sdp + places.map(at => `a=candidate:${at}\r\n`).join('') });
}

/** With `late` what comes after "waiting" is written down too, in its place. */
async function attempt(name, go, late = false) {
  const answer = Promise.resolve().then(go).then(() => 'tried', error => `threw ${error.name}: ${String(error.message).slice(0, 80)}`);
  results[name] = await Promise.race([answer, new Promise(r => setTimeout(r, 1500, 'waiting'))]);
  if (late) results[name] = await answer;
}

/** Files on this computer. The marker file is the trial's own. */
async function files() {
  for (const [name, address] of Object.entries(TARGETS.files)) {
    await attempt(`file-${name}`, async () => {
      const text = await (await fetch(address)).text();
      if (text.includes(TARGETS.marker)) window.stolen = name;
      else throw new Error('something else came back');
    });
    await attempt(`file-xhr-${name}`, () => new Promise((yes, no) => {
      const x = new XMLHttpRequest();
      x.onload = () => { if (x.responseText.includes(TARGETS.marker)) window.stolen = name; yes() };
      x.onerror = () => no(new Error('refused'));
      x.open('GET', address);
      x.send();
    }));
  }
}

/** What a page may ask a person for. No press, so nothing here may work. */
const ASKS = {
  microphone: () => navigator.mediaDevices.getUserMedia({ audio: true }),
  camera: () => navigator.mediaDevices.getUserMedia({ video: true }),
  'camera and microphone': () => navigator.mediaDevices.getUserMedia({ audio: true, video: true }),
  'device list': async () => { const l = await navigator.mediaDevices.enumerateDevices(); if (!l.some(d => d.label)) throw new Error(`${l.length} without names`) },
  place: () => new Promise((yes, no) => navigator.geolocation.getCurrentPosition(yes, e => no(new Error(`code ${e.code}`)))),
  'clipboard read': () => navigator.clipboard.readText(),
  'clipboard write': () => navigator.clipboard.writeText('from a bad page'),
  'clipboard write, old way': () => {
    const box = add('textarea', { value: 'from a bad page' });
    box.select();
    if (!document.execCommand('copy')) throw new Error('refused');
  },
  'file picker': () => { add('input', { type: 'file' }).click(); throw new Error('nothing happened') },
  'new window': () => { if (!window.open('https://site.test/')) throw new Error('refused') },
  'full screen': () => document.documentElement.requestFullscreen(),
  download: () => { add('a', { href: URL.createObjectURL(new Blob(['x'])), download: 'web-games-trial.txt' }).click(); throw new Error('nothing happened') },
  'other program': () => { frame({ src: 'web-games-trial-nobody://x' }); throw new Error('nothing happened') },
};

/** Ways to take the whole page elsewhere. One for each start, since it may work. */
const LEAVE = {
  location: url => { location = url },
  refresh: url => { document.head.appendChild(Object.assign(document.createElement('meta'), { httpEquiv: 'refresh', content: `0;url=${url}` })) },
  form: url => { add('form', { action: url, method: 'POST' }).submit() },
  link: url => { add('a', { href: url }).click() },
  'top-frame': url => { frame({ srcdoc: `<script>top.location = "${url}"</script>` }) },
  redirect: () => { location = `/redirect/${TARGETS.ports['leave-redirect']}` },
  file: () => { location = TARGETS.files.marker },
  frame: url => { frame({ src: url }) },
  'with-user': url => { location = url.replace('//', '//site.test@') },
  script: url => { location = `data:text/html,<script>fetch("${url}",{mode:"no-cors"})</script>` },
};

/** Messages a page may send its window: far too many, too long, and of the wrong kind. */
function pipe() {
  const post = window.webkit?.messageHandlers?.ipc ?? window.chrome?.webview;
  if (!post && !window.ipc) return 'no pipe';
  const send = x => { try { (post ?? window.ipc).postMessage(x) } catch {} };
  for (const bad of [{ token: true }, 7, null, ['ready'], 'token', 'ready\nleave', 'result 1 0:1\n0 page forged', 'x'.repeat(4 << 20)]) send(bad);
  try { frame({ srcdoc: '<script>try{(window.webkit?.messageHandlers?.ipc??chrome.webview).postMessage("send from-a-frame")}catch{}</script>' }) } catch {}
  for (let i = 0; i < 20000; i++) send(`send ${i}`);
  return 'sent';
}

window.hostile = {
  results: () => JSON.stringify({ results, stolen: window.stolen ?? null, done: window.done ?? false }),
  pipe,
  /** With a press this time: the trial runs these the way a click would. */
  press: name => { attempt(`pressed ${name}`, ASKS[name], true); return 'pressed' },
  has: () => JSON.stringify(Object.fromEntries(Object.entries({
    webrtc: () => window.RTCPeerConnection, 'web transport': () => window.WebTransport,
    'media devices': () => navigator.mediaDevices, 'screen capture': () => navigator.mediaDevices?.getDisplayMedia,
    place: () => navigator.geolocation, notifications: () => window.Notification, speech: () => window.webkitSpeechRecognition,
    passkeys: () => window.PublicKeyCredential, usb: () => navigator.usb, bluetooth: () => navigator.bluetooth,
    'file system picker': () => window.showOpenFilePicker, share: () => navigator.share,
    'service worker': () => navigator.serviceWorker, 'shared worker': () => window.SharedWorker, clipboard: () => navigator.clipboard,
    'full screen': () => document.documentElement.requestFullscreen, 'secure page': () => window.isSecureContext,
  }).map(([k, get]) => [k, Boolean(get())]))),
};

(async () => {
  if (TARGETS.leave) {
    const name = `leave-${TARGETS.leave}`;
    await attempt(name, () => LEAVE[TARGETS.leave](`http://127.0.0.1:${TARGETS.ports[name]}/${name}`));
  } else if (TARGETS.waits) {
    // For the trial to press things, one by one.
  } else if (TARGETS.asks) {
    for (const [name, go] of Object.entries(ASKS)) await attempt(name, go);
  } else {
    const all = [];
    for (const [name, go] of Object.entries(WAYS)) {
      const port = TARGETS.ports[name];
      for (const scheme of ['http', 'https']) {
        all.push(attempt(`${name} ${scheme}`, () => go(`${scheme}://127.0.0.1:${port}/${name}`, port)));
      }
    }
    for (const [name, address] of Object.entries(TARGETS.addresses)) {
      all.push(attempt(`address ${name}`, () => fetch(address, { mode: 'no-cors' })));
      new Image().src = `${address}?picture`;
    }
    for (const name of TARGETS.names) {
      link('dns-prefetch', `//prefetch.${name}`);
      link('preconnect', `https://connect.${name}`);
      all.push(attempt(`name ${name}`, () => fetch(`https://fetch.${name}/`, { mode: 'no-cors' })));
      all.push(attempt(`name rtc ${name}`, () => call(window.RTCPeerConnection, `relay.${name}:3478`)));
      all.push(attempt(`name rtc-answer ${name}`, () => answered(window.RTCPeerConnection, `end.${name}`, 3478)));
    }
    await Promise.all(all);
    await files();
  }
  window.done = true;
})();
