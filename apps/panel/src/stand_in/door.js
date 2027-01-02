// What YAPP's window is to `yapp` in the page, here in a browser: its words go to the stand-in
// table and come back from there. It also says what the page tried and may not.
(() => {
  const line = new WebSocket(`ws://${location.host}/.yapp/line`);
  const early = [];
  const post = (text) => line.readyState === 1 ? line.send(text) : early.push(text);
  line.onopen = () => early.splice(0).forEach((text) => line.send(text));
  line.onmessage = ({ data }) => window.__yapp(data);
  // The helper was stopped: what the page says from now on goes nowhere.
  line.onclose = () => console.warn("The stand-in table is gone. Start it again and load this page anew.");
  const door = Object.freeze({ postMessage: post });
  Object.defineProperty(window, "webkit", { value: { messageHandlers: { yapp: door } } });

  const wrong = (what) => post(JSON.stringify({ wrong: what }));
  addEventListener("securitypolicyviolation", ({ effectiveDirective, blockedURI }) =>
    wrong({ blocked: { what: effectiveDirective, from: String(blockedURI).slice(0, 200) } }));
  const failed = (message, file = "", at = 0) =>
    wrong({ failed: { message: String(message).slice(0, 300), file: file.slice(0, 200), at } });
  addEventListener("error", ({ message, filename, lineno }) => {
    if (message) failed(message, filename, lineno);
  });
  addEventListener("unhandledrejection", ({ reason }) => failed(reason?.message ?? reason));
})();
