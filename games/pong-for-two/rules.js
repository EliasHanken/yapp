// The rules of Pong: where the ball goes, who gets a point and who wins. Nothing in here knows of
// YAPP, of a screen or of a clock, so it can be tested without any of them.
"use strict";

const WIDE = 640, HIGH = 360, BALL = 12, PADDLE = 72;
/** Where the ball's middle is when it touches the left paddle: 24 to the paddle, which is 10 thick. */
const LINE = 24 + 10 + BALL / 2;
/** How fast a paddle goes, in a second; the ball's first speed, the most, and what a hit adds. */
const PADDLE_SPEED = 320, SERVE = 260, FASTEST = 560, FASTER = 1.06;
const TO_WIN = 5;
/** Seconds before the ball goes: time to look where it is. */
const BREATH = 1;
/** Seconds a place is kept for a player who is away. */
const KEPT = 30;

const within = (least, most, n) => Math.min(most, Math.max(least, n));

/** The field before a round. Side 0 is on the left. */
const begins = () => ({
  on: false, points: [0, 0], paddles: [(HIGH - PADDLE) / 2, (HIGH - PADDLE) / 2],
  ball: [WIDE / 2, HIGH / 2], speed: [0, 0], wait: BREATH,
});

/** The ball is in the middle, and goes to `side` after a breath. */
function serve(game, side) {
  game.ball = [WIDE / 2, HIGH / 2];
  game.speed = [side ? SERVE : -SERVE, SERVE * (Math.random() - 0.5)];
  game.wait = BREATH;
}

/** The ball flies for `seconds`. Gives the side that missed it, or `null`. */
function move(game, seconds) {
  const { ball, speed, paddles } = game;
  // In small steps: after one long one the ball could be behind a paddle it should have hit.
  for (let left = seconds; left > 0; left -= 1 / 120) {
    const step = Math.min(left, 1 / 120), was = ball[0];
    ball[0] += speed[0] * step;
    ball[1] += speed[1] * step;
    if (ball[1] < BALL / 2 || ball[1] > HIGH - BALL / 2) {
      ball[1] = within(BALL / 2, HIGH - BALL / 2, ball[1]);
      speed[1] = -speed[1];
    }
    const side = speed[0] > 0 ? 1 : 0;
    const line = side ? WIDE - LINE : LINE;
    const off = ball[1] - (paddles[side] + PADDLE / 2);
    const reaches = side ? was < line && ball[0] >= line : was > line && ball[0] <= line;
    if (reaches && Math.abs(off) <= (PADDLE + BALL) / 2) {
      const fast = Math.min(FASTEST, Math.abs(speed[0]) * FASTER);
      ball[0] = line;
      speed[0] = side ? -fast : fast;
      // The further from the paddle's middle, the steeper.
      speed[1] = (off / (PADDLE / 2)) * fast * 0.8;
    }
    if (ball[0] > 0 && ball[0] < WIDE) continue;
    ball[0] = within(0, WIDE, ball[0]);
    return side;
  }
  return null;
}

/** A round goes on for `seconds`. */
function play(game, seconds) {
  game.wait = Math.max(0, game.wait - seconds);
  if (game.wait > 0) return;
  const missed = move(game, seconds);
  if (missed === null) return;
  game.points[1 - missed] += 1;
  serve(game, missed);
  if (game.points[1 - missed] < TO_WIN) return;
  game.on = false;
  game.round += 1;
}
