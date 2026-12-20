// The verifier against the same vectors as the server and the Rust SDK
// (apps/server/src/apps/signing.rs in the YAPP repository). Run: node --test.

import { test } from "node:test";
import assert from "node:assert/strict";
import { Seen, parseEvent, sign, verify } from "./verify.ts";

const NOW = 1_765_880_130;
const BODY = Buffer.from('{"a":1}');
const NEW = "v1=ef1334a9d5639a181b46acb9cb4b25eb33218ed552c8cee85938b01106d33558";
const OLD = "v1=649a42398743f972641bb970bfb2050325e203f55279c6b59d3659efba7eed09";

test("signatures match the server's vectors", () => {
  assert.equal(sign("yapp_whsec_test", NOW, BODY), NEW);
  assert.equal(sign("yapp_whsec_old", NOW, BODY), OLD);
});

test("right passes; wrong, stale and forged fail", () => {
  const ts = String(NOW);
  assert.deepEqual(verify(ts, NEW, BODY, ["yapp_whsec_test"], NOW), { ok: true });
  assert.equal(verify(ts, NEW, BODY, ["yapp_whsec_other"], NOW).ok, false);
  assert.equal(verify(ts, NEW, Buffer.from('{"a":2}'), ["yapp_whsec_test"], NOW).ok, false);
  assert.equal(verify(ts, NEW, BODY, ["yapp_whsec_test"], NOW + 301).ok, false);
  assert.equal(verify(undefined, NEW, BODY, ["yapp_whsec_test"], NOW).ok, false);
  assert.equal(verify("9".repeat(5000), NEW, BODY, ["yapp_whsec_test"], NOW).ok, false);
});

test("during a rotation either secret passes", () => {
  const both = `${NEW},${OLD}`;
  const ts = String(NOW);
  assert.equal(verify(ts, both, BODY, ["yapp_whsec_test"], NOW).ok, true);
  assert.equal(verify(ts, both, BODY, ["yapp_whsec_old"], NOW).ok, true);
  assert.equal(verify(ts, OLD, BODY, ["yapp_whsec_test", "yapp_whsec_old"], NOW).ok, true);
  assert.equal(verify(ts, both, BODY, ["yapp_whsec_third"], NOW).ok, false);
});

test("a delivery id counts once while remembered", () => {
  const seen = new Seen(1000);
  assert.equal(seen.firstTime("a", 0), true);
  assert.equal(seen.firstTime("a", 999), false);
  assert.equal(seen.firstTime("a", 1000), true);
  seen.forget("a");
  assert.equal(seen.firstTime("a", 1000), true);
});

test("only an object with a delivery id is an event", () => {
  const event = parseEvent(Buffer.from('{"delivery_id":"d1","type":"interaction","data":{}}'));
  assert.equal(event?.delivery_id, "d1");
  for (const body of ["null", "[]", '"text"', "{}", '{"delivery_id":1}', "{"]) {
    assert.equal(parseEvent(Buffer.from(body)), null, body);
  }
});
