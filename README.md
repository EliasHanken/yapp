# YAPP

> Working codename, not a cleared brand.

A free, open-source, performance-first communication and collaboration platform for
desktop: talk, work, play and build together. Self-hosted and managed instances run the
same software.

**Status: pre-alpha, milestone M0 (technical proof).** Nothing here is production-ready.
Do not expose any server from this repository to the internet.

## Where things are

| Path | What |
|---|---|
| [`AGENT.md`](AGENT.md) | Founding engineering brief (the spec) |
| [`ui-concepts.html`](ui-concepts.html) | Illustrative design concepts (design reference only) |
| [`docs/plans/2026-12-13-m0.md`](docs/plans/2026-12-13-m0.md) | M0 implementation plan |
| [`docs/vision.md`](docs/vision.md) | Product vision |
| [`docs/architecture.md`](docs/architecture.md) | Architecture and boundaries |
| [`docs/roadmap.md`](docs/roadmap.md) | Milestones and gates |
| [`docs/adr/`](docs/adr/) | Architecture decision records |
| [`docs/security/threat-model.md`](docs/security/threat-model.md) | Threat model |
| [`docs/benchmarks/`](docs/benchmarks/) | Benchmark method and results |
| [`docs/design/`](docs/design/) | Design principles and tokens |

## Licensing

The product (server, desktop apps, CLI) is licensed under **AGPL-3.0-only**. Shared contract
crates intended for third-party clients and integrations (`domain`, `protocol`,
`client-core`, and later SDKs) are licensed under **Apache-2.0 OR MIT**. Each crate's
`Cargo.toml` states its license; license texts are in [`LICENSES/`](LICENSES/). See
[ADR-0001](docs/adr/0001-licensing.md).
