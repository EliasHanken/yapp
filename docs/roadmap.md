# Roadmap

Each milestone ends with a runnable demo, test results, measurements, known limitations and
a go/no-go recommendation. We never start the next milestone automatically. The source of
truth for scope is [`AGENT.md`](../AGENT.md) §13 and §15.

| Stage | Deliverable and gate | Status |
|---|---|---|
| **M0** | UI comparison + Rust server/client proof: two clients exchange persisted messages, cached history scrolling, reconnect without duplicates, basic permission isolation; documented benchmarks and cross-platform evidence; UI choice in ADR. | **Built; awaiting founder evidence runs and go/no-go** — [plan](plans/2026-12-13-m0.md), [report](reports/m0.md). UI choice open ([ADR-0008](adr/0008-desktop-ui-framework.md)) |
| M1 | Private chat alpha: accounts, sessions, workspaces, roles, channels, DMs, read state, cache/outbox, attachments, search, basic moderation; documented self-hosting and restore test. | Not started |
| M2a | Voice alpha: WebRTC rooms, push-to-talk, devices, mute/deafen, diagnostics; multi-user and impaired-network tests. | Not started |
| M2b | Native screen sharing: window/display selection, receiver, stop controls, adaptive 1080p/60 target, platform capability reporting. | Not started |
| M3 | Extensibility foundation: scoped bot installs, versioned events, declarative widget, package manifest, permission and quota tests. | Not started |
| M4 | Native calendar, RSVP, meeting links and workspace templates; recurrence/DST tests. | Not started |
| M5 | Studio custom-page vertical slice (leaderboard or event dashboard). | Not started |
| M6 | Play vertical slice: isolated 2D runtime, authoritative multiplayer Pong. | Not started |
| M7 | Shared Library and collaborative Studio. | Not started |
| M8 | Connectors and workflows. | Not started |
| M9 | Optional AI + MCP. | Not started |
| M10 | Expand video, productivity, visual scripting, richer games by adoption. | Not started |
| Later | Mobile, federation, private E2EE, 3D worlds, multi-region, commercial hosting — each a separate spec. | — |

## M0 working decisions (2026-12-13)

- Licensing: AGPL-3.0-only product, Apache-2.0 OR MIT shared contracts ([ADR-0001](adr/0001-licensing.md)).
- UI comparison: GPUI and Tauri + React each build the same workload, timeboxed.
- Cross-platform evidence: produced by running the scripts in `scripts/xplat/` on the
  founder's own Windows and Linux machines. No hosted CI yet.
- Checkpoint: plan and ADR candidates are reviewed before implementation begins.
