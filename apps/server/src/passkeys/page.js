"use strict";
(() => {
  const main = document.querySelector("main");
  const go = document.getElementById("go");
  const back = document.getElementById("back");
  const say = (words) => { document.getElementById("say").textContent = words; };
  const adding = main.dataset.kind === "add";
  if (!window.PublicKeyCredential || !navigator.credentials) {
    say("This browser can't use passkeys here. Try another one, or use your password in YAPP.");
    return;
  }

  // Bytes travel as base64url without padding.
  const bytes = (text) =>
    Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
  const text = (buffer) =>
    btoa(String.fromCharCode(...new Uint8Array(buffer)))
      .replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

  const publicKey = JSON.parse(main.dataset.options);
  publicKey.challenge = bytes(publicKey.challenge);
  if (publicKey.user) publicKey.user.id = bytes(publicKey.user.id);
  for (const known of publicKey.excludeCredentials || []) known.id = bytes(known.id);

  const answerWith = (credential) => {
    const from = credential.response;
    const response = { clientDataJSON: text(from.clientDataJSON) };
    if (adding) {
      response.attestationObject = text(from.attestationObject);
    } else {
      response.authenticatorData = text(from.authenticatorData);
      response.signature = text(from.signature);
      response.userHandle = from.userHandle ? text(from.userHandle) : null;
    }
    const rawId = text(credential.rawId);
    return { id: rawId, rawId, type: credential.type, response, extensions: {} };
  };

  go.addEventListener("click", async () => {
    go.disabled = true;
    say("");
    let credential;
    try {
      credential = adding
        ? await navigator.credentials.create({ publicKey })
        : await navigator.credentials.get({ publicKey });
    } catch (error) {
      go.disabled = false;
      say(error.name === "InvalidStateError"
        ? "This device already has a passkey for you here."
        : "Nothing happened: it was cancelled, ran out or didn't work. You can try again.");
      return;
    }
    // From here the page is used up, whatever comes back.
    go.hidden = true;
    try {
      const reply = await fetch(location.pathname + "/answer", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(answerWith(credential)),
      });
      if (!reply.ok) throw new Error("refused");
      back.elements.code.value = (await reply.json()).code;
    } catch {
      say("That passkey didn't work. Go back to YAPP and press the button again.");
      return;
    }
    say("Handing back to YAPP…");
    back.submit();
  });
  go.hidden = false;
  go.focus();
})();
