// `yapp`: all a game's page has to say something and to hear something. YAPP puts this into
// every page before the page's own scripts run. What it posts is checked in the window, word
// by word: whatever a page changes in here, it changes for itself alone.
(() => {
  // On Windows it's put into every frame as well, and a frame has none.
  if (window !== window.top) return;
  // The Mac's, or Windows'.
  const door = window.webkit?.messageHandlers?.yapp ?? window.chrome?.webview;
  if (!door) return;
  // One line of text: the signs between U+007F and U+009F aren't text, and are written out as
  // those below U+0020 already are.
  const written = (sign) => "\\u" + sign.charCodeAt(0).toString(16).padStart(4, "0");
  const post = (said) => door.postMessage(JSON.stringify(said).replace(/[\u007f-\u009f]/g, written));
  const ears = [];
  // What arrives before the page listens. The window holds nearly all of it back itself; this
  // is for what was already on its way. More than a megabyte is let go, and the page is told.
  let early = [], room = 1 << 20, missed = false;
  // Who is at the table, as last heard. Nobody, while there's none.
  let me = null, lead = null, people = [], program = false;

  const give = (m, from) => {
    for (const ear of ears) {
      try { ear(m, from); } catch (error) { console.error(error); }
    }
  };
  const take = (text) => {
    const heard = JSON.parse(text);
    if (heard === "missed") {
      // Something that was meant for this page is gone. It hears so, and comes in afresh.
      give({ missed: true }, "yapp");
      return post("afresh");
    }
    if (heard.here) {
      ({ lead, people, program } = heard.here);
      me = people.find((one) => one.seat === heard.here.me) ?? null;
      return give({ here: { me, lead, people, program } }, "yapp");
    }
    const { from, m } = heard.say ?? heard.now;
    give(m, from === "program" ? from : from.seat);
  };
  const arrives = (text) => {
    if (ears.length) return take(text);
    if (missed) return;
    room -= text.length;
    if (room >= 0) return void early.push(text);
    early = [];
    missed = true;
  };

  Object.defineProperty(window, "__yapp", { value: (text) => { arrives(String(text)); } });
  Object.defineProperty(window, "yapp", { value: Object.freeze({
    // You, as {seat, name}, and `null` while you're at no table: what's said then goes nowhere.
    // Then everybody there with you among them, and the seat of whoever leads. Each time they
    // change an ear hears {here: {me, lead, people, program}} from "yapp".
    get me() { return me; },
    get people() { return people; },
    get lead() { return lead; },
    // Whether the game's own program is there. While it isn't, what's said to it is lost. With no
    // `me` it's true only while nobody is at your computer: any input there sits you down again.
    get program() { return program; },
    // Arrives, in order. `to`: "all" the others, "program", "lead" (you too, if you do), or a
    // seat's number. A leader can go at any moment, and what was on its way to them is lost: if
    // `lead` changes before you heard an answer, say it again. So every page should know enough
    // of the game to lead it.
    say: (m, to = "all") => post({ say: { to: typeof to === "number" ? { seat: to } : to, m } }),
    // Only the newest counts: where I stand now.
    now: (m) => post({ now: { m } }),
    // How it goes for whoever plays here, in a few words: yapp.score("4 of 6 tries"). It stands on
    // their line in the channel, as what the game said, for everybody who reads it. 40 characters
    // at most, and only the newest counts. Without words it goes away.
    score: (text) => post({ score: { text: String(text ?? "") } }),
    // `ear(message, from)`: from a seat's number, "program", or "yapp" for a word of YAPP's own.
    // What came before the first `hear` waited, and comes first. {missed: true} from "yapp":
    // something is lost, so ask whoever leads how things are.
    hear: (ear) => {
      if (typeof ear !== "function") throw new TypeError("yapp.hear takes a function");
      ears.push(ear);
      if (ears.length > 1) return;
      if (missed) take('"missed"');
      missed = false;
      for (const text of early.splice(0)) take(text);
      post("listens");
    },
  }) });
  post("begins");
})();
