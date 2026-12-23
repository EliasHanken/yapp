# ADR-0001: Licensing and dependency policy

- Status: **accepted**
- Date: 2026-12-13
- Deciders: founder

## Context

YAPP must stay free and open, and official hosting must run the same code as self-hosted
instances. A permissive product license would let a third party run a closed, modified
hosted fork. At the same time, bot authors, alternative clients and integrators need to
embed our contracts without copyleft obligations. The brief names AGPL-3.0 for the
product with permissive SDKs as the candidate.

## Decision

1. **Product code is `AGPL-3.0-only`.** This covers `apps/*` (server, desktop apps, CLI),
   `benchmarks/*` and future server modules. It is the workspace default in `Cargo.toml`.
2. **Shared-contract crates are `Apache-2.0 OR MIT`.** This covers `crates/domain`,
   `crates/protocol`, `crates/client-core`, `crates/fixtures`, and future
   `extension-sdk` and TypeScript SDK packages. Each declares the license in its own
   `Cargo.toml` / `package.json`.
3. Permissively licensed crates must never depend on AGPL crates, so the dependency
   direction is product → contracts only.
4. **`-only`, not `-or-later`.** We do not pre-accept future license versions we haven't
   read. Moving to a later version would require a deliberate relicensing decision, which
   rule 6 keeps possible.
5. **Allowed dependency licenses** (enforced by `cargo deny`, and by a checked npm list for
   the Tauri frontend): MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause,
   BSD-3-Clause, ISC, Zlib, Unicode-3.0, CC0-1.0, MPL-2.0 (file-level copyleft; allowed
   in product code only), OpenSSL-compatible terms only if unavoidable. Anything else —
   including GPL-2.0-only (incompatible with AGPL-3.0), SSPL, BUSL, Commons Clause, or no
   license — requires a new ADR.
   *Amendment (2026-12-13, founder):* BlueOak-1.0.0 and Python-2.0 are also allowed, for
   **development-only** JavaScript tooling (today ESLint's `minimatch`,
   `@isaacs/nonrecursive-glob-match` and `argparse`). Both are OSI-approved permissive
   licences. They stay disallowed in anything that ships in a bundle or binary.
   *Amendment (2026-12-15, accepted with the pull request that adds it):* CC-BY-4.0 is
   allowed for bundled **artwork and fonts**, never code: today the Twemoji flags font
   (`apps/desktop-gpui/assets/fonts/`). It asks only for credit, a link to the licence and
   a note of changes, which the asset's README and the third-party notices give; the FSF
   lists it as compatible with GPLv3.
6. **Contributions use the Developer Certificate of Origin** (`Signed-off-by`). No CLA.
   We accept that relicensing would then require contributor consent.
7. Codec, media and font licensing (H.264, AV1, bundled fonts) is audited per milestone
   before distribution.

## Alternatives considered

- **Apache-2.0 / MIT everywhere:** maximises adoption, but allows closed hosted forks that
  undercut the self-hosted promise.
- **AGPL everywhere:** would force bots and third-party clients that link our SDK under
  AGPL, which suppresses the ecosystem.
- **Source-available (BUSL and similar):** not open source; it conflicts with the product
  contract.

## Consequences

- Hosted modified forks must offer their source to their users.
- `client-core` is permissive, so a future third-party or mobile client can embed it. That
  keeps the core of any client experience reusable, deliberately.
- Every new dependency gets a license check. A provenance check is needed for republished
  forks (for example the `gpui-pre` crate used by `gpui-component`; see the M0 plan).
- Revisit if a key dependency's license changes, or before the first public release.

## Amendment 2026-12-13: open core (founder)

The founder chose **open core** so the project can earn money without locking what people
need:

1. **The core stays `AGPL-3.0-only`**: desktop app, server, chat, voice, screen share and
   everything a self-hosted community needs. Self-hosting stays complete and free.
2. **Hosted-service parts may be closed**: billing and plans, the shop and cosmetics
   catalog, anti-abuse and spam detection (secrecy makes it harder to evade), and
   scaling infrastructure. They live outside this repository and plug into the core
   through ordinary interfaces; the core never depends on them.
3. **Rule 6 changes: a contributor licence agreement (CLA) replaces the DCO**, adopted
   before the first outside contribution. It keeps the founder able to relicense and to
   sell commercial licences. Until then all code is the founder's.
4. The context line "official hosting must run the same code" now means the same
   **core**: hosted extras add to it, they never fork or degrade it.
5. Nothing closed may be needed to talk, work or play, and no client-side lock is ever
   used to sell something (the client is open, so it would mean nothing anyway).

## Amendment [date of acceptance]: the contributor agreement is in force (founder)

Rule 6, as changed by point 3 above, is now carried out by [CLA.md](../../CLA.md), version 1.

1. **Contributors keep their copyright** and let the project offer their work under any licence,
   commercial ones included.
2. **The project promises back** that a contribution it publishes stays available under the
   licence it came in under. So nobody's contribution can end up only in something closed.
3. **It covers earlier contributions** of those who agree. Some came in before the agreement
   existed. Until their authors agree, the project has them only under the licence of the part they
   went into, and offers those parts under no other licence.
4. **One comment signs it.** [CLA-SIGNATURES.md](../../CLA-SIGNATURES.md) lists GitHub names,
   versions, days and links, and nothing private. The one who merges a first pull request checks
   the list and adds the line.
5. **The licence goes to the project, not to everyone**, unlike in the Apache text it follows.
   Otherwise contributed parts could be used without the AGPL's conditions.

**Not chosen:** taking over the copyright (more than we need, and more than people should give);
the DCO (doesn't allow other licences); a bot that checks signatures.

**Revisit** when checking by hand is forgotten once, or when more than a few new people contribute
each month. A bot such as CLA Assistant then asks by itself and blocks the merge until someone has
agreed. It is an outside service that keeps the signatures in its own database.
