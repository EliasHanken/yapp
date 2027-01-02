// What the page says below the field, and which buttons stand there. A screen reader reads it
// aloud each time it changes, so there's no clock in it.
"use strict";

function words(table) {
  const { game, side, yapp, i } = table, { places, points } = game;
  const button = (label, is) => ({ label, is });
  const says = (text, ...buttons) => ({ says: text, buttons });
  if (!yapp.me && !i.knows) return says("Pong is for two. Play it in a channel, and ask a friend to join you.");
  if (!yapp.me) return says("You're not at the table right now. YAPP is bringing you back.");
  if (!i.knows) return says("Coming in…");

  const plays = side >= 0, watch = button("Only watch", { plays: false });
  const mayPlay = !plays && places.some((place) => !place || place.gone >= KEPT);
  const buttons = mayPlay ? [button("Play", { plays: true })] : [];
  const away = places.find((place) => place?.gone);
  const names = places.map((place, n) => (n === side ? "You" : place?.name));

  if (!table.leads && game.on && table.clock() - table.heard > SILENT) {
    return says(`Nothing comes from ${table.leader?.name}. If that stays so, the next one leads in a moment.`);
  }
  if (away && away.gone < KEPT) return says(`${away.name} is away. Their place is kept for half a minute.`);
  if (away) return says(`${away.name} is away. Whoever watches can take their place.`, ...buttons);
  if (places.includes(null)) {
    return says(plays ? "Waiting for somebody to play with you." : "There's a free place.", ...(plays ? [watch] : buttons));
  }
  if (game.on) {
    if (points.some(Boolean)) return says(`${names[0]} ${points[0]}, ${names[1]} ${points[1]}.${plays ? "" : " You're watching."}`);
    return says(`The first with ${TO_WIN} points wins.${plays ? "" : " You're watching."}`);
  }
  const winner = points.indexOf(TO_WIN);
  const [most, least] = [Math.max(...points), Math.min(...points)];
  const won = winner < 0 ? "" : `${names[winner]} won ${most} to ${least}. `;
  if (!plays) return says(`${won}${names[0]} and ${names[1]} play next.`);
  const start = winner < 0 ? "Start" : "Play again";
  if (i.ready === game.round) return says(`${won}Waiting for ${names[1 - side]} to press ${start}.`, watch);
  const how = won ? "" : " Move with ↑ and ↓, or the mouse.";
  return says(`${won}Press ${start} when you're ready.${how}`, button(start, { ready: game.round }), watch);
}
