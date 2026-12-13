# Vision

**Talk, work, play and build together** — in one fast, calm, open desktop application.

## The product

YAPP combines the social experience of community chat and voice, the productivity of team
collaboration suites, and an extensible platform for apps, automation and (later) playable
community experiences. One application, many workspace configurations: gaming groups,
open-source projects, professional teams and clubs. Templates configure modules,
navigation, roles and defaults; they do not fork the product.

## What we believe

- **Speed is a feature.** Instant cached navigation, low idle resource use and excellent
  voice come before feature breadth. The product should feel remarkably fast before it
  feels feature-complete.
- **Open core.** Everything a community needs to talk, work and play is free and open
  source (AGPL), and a self-hosted server runs it all without a central account. Official
  hosting runs the same core, plus closed parts that only a hosted service needs (billing,
  the shop, anti-abuse, scaling). **People pay for what costs us something, never for an
  artificial lock** (founder 2026-12-13): capacity and storage on our hosting, cosmetics,
  services, support. Never ads, selling data, degraded voice, or paywalled privacy and
  security. See [ADR-0001](adr/0001-licensing.md) and the business section of the
  [roadmap](roadmap.md).
- **The user owns their data.** Privacy, export, deletion and predictable behaviour are
  product features, not marketing claims. We never claim a security or performance
  property we have not measured or verified.
- **Native-feeling desktop.** Keyboard-first, accessible, respectful of platform
  conventions on macOS, Windows and Linux. Not a mobile layout stretched to a desktop.
- **Extensible without bloat.** The core owns identity, permissions, messaging and
  realtime transport. Everything else — calendars, bots, workflows, AI, games — plugs in
  through scoped, auditable, revocable capabilities and can fail without taking chat or
  voice down with it.
- **AI is optional.** Core chat never requires an AI provider. Agents are labelled,
  scoped service principals with budgets and audit trails.

## Who it is for

All three audiences (communities, open-source projects, professional teams) are long-term
targets. We validate with **one small real community first** and do not chase full parity
with any existing product.

## Out of scope (for now)

Mobile clients (separate future spec; the Rust client core stays portable for it),
federation, end-to-end encryption of private conversations, 3D worlds, multi-region
hosting, payments and a public marketplace. Each needs its own threat-modelled design.
