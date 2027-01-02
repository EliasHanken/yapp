# Project YAPP — founding engineering brief

YAPP is a working codename, not a cleared brand. You are the founding engineer and technical product partner. Build a free, open-source, performance-first communication and collaboration OS: Discord's social experience, Teams' productivity, and an extensible application/automation platform, without a bloated core. Long-term, add collaborative creation and playable community experiences inspired by Roblox Studio, without attempting Roblox-scale engine parity. The product promise is: talk, work, play and build together. The founder develops on macOS (Apple Silicon); Windows, macOS and Linux are first-class desktop targets. Mobile is explicitly out of scope for this specification; preserve a portable client core for a separate future mobile spec.

## 1. Product contract

- One application, many workspace configurations: gaming, open-source development, professional teams, clubs. Templates configure modules, navigation, roles and defaults rather than fork the product.
- Official managed hosting and independent self-hosted instances run the same software. Connect to multiple instances in one client. Federation is a future protocol project, not an MVP dependency. Identity is instance-scoped initially; never assume usernames are globally unique.
- Core capabilities remain free and open. Potential business: managed hosting, support, backups and dedicated deployments, not artificial voice-quality or feature restrictions. Propose licensing ADR (AGPL-3.0 for product, permissive SDKs is a candidate); check all dependencies and licensing compatibility before adoption.
- Native-feeling, excellent voice, instant cached navigation, keyboard accessibility, privacy, user-controlled data and predictable resource use are product features, not marketing claims.
- All three audiences are long-term targets; validate the initial product with one small real community first. Do not attempt full Discord/Teams parity.

## 2. Working agreement

Inspect the repository and toolchain first. If empty, initialize a Cargo workspace and a minimal docs structure. Use stable Rust unless a documented dependency demands otherwise. Pin toolchain and lockfile, avoid unnecessary unsafe, and isolate OS-specific code. Never claim benchmarks, security properties or cross-platform compatibility without evidence. Do not invent test results. Do not implement all roadmap stages in one run.

Maintain `docs/vision.md`, `docs/architecture.md`, `docs/roadmap.md`, `docs/adr/`, `docs/security/threat-model.md`, `docs/benchmarks/`, and `docs/design/`. Each milestone ends with a runnable demo, test results, measurements, known limitations, and a go/no-go recommendation. Freeze reproducible benchmark inputs and machine/compiler/build details. Use small reviewable commits; do not push, publish or provision paid resources without approval. Start with M0 only, then report and seek direction before M1. Prefer working vertical slices over empty crate scaffolding.

Tests while you work: `scripts/one-test.sh server <file>` (or `client`) for one file, in seconds, instead of the program with all of them. Before handing back: the whole program of each crate you touched, through `scripts/test-postgres.sh` if its tests use a database (a Postgres for this folder alone; on a shared one, two folders break each other's tests), and `scripts/try-changed-tests.py`, which runs new and changed tests 30 times. Never copy another folder's `target`: it can run programs built from other files. How each works: docs/development.md, Every day.

## 3. Architecture

```mermaid
flowchart TB
  D[Desktop UI] --> C[Portable Rust client core]
  C --> L[(SQLite cache and outbox)]
  C -->|HTTPS and WebSocket| G[Axum application and realtime gateway]
  G --> A[Auth / roles / workspace / messaging]
  A --> P[(PostgreSQL + transactional outbox)]
  A --> O[Local or S3 object storage]
  G --> E[Event dispatcher and module API]
  E --> W[Isolated workers: bots / connectors / workflows / MCP]
  G -->|short-lived scoped media credentials| M[Media control]
  C -->|WebRTC encrypted media| S[SFU and TURN]
  M --> S
```

Start with one modular Rust application server and separate media service. Use in-process dispatch initially with a durable database outbox; add NATS/JetStream or comparable broker only when multi-node delivery actually requires it. Keep bounded queues, backpressure, graceful shutdown, idempotent handlers and explicit resource budgets. Separate control plane, media plane, extension execution plane and (later) interactive experience simulation plane. Share identity and authorization contracts, not process lifetimes or unbounded resource pools. A slow extension or upload must not degrade chat or calls. Start without Kubernetes, federation, distributed database or custom transport.

Candidate stack (validate, not mandates): Tokio, Axum, SQLx, PostgreSQL, SQLite, rustls, serde, tracing/OpenTelemetry, WebSocket over TLS, HTTP JSON API with versioned schema. Use JSON first; compare binary codecs only if measurements justify. PostgreSQL FTS before external search. Local filesystem or S3 storage behind a narrow interface. Server-authoritative permissions for every query, command, subscription, search result, attachment and event. Never trust client UI gating.

Suggested workspace boundaries, create only as needed:
```
apps/desktop, apps/server, apps/cli
crates/domain, crates/protocol, crates/client-core, crates/sync,
crates/storage, crates/gateway, crates/authz, crates/media,
crates/extension-sdk, crates/extension-runtime, crates/ui-kit
modules/calendar, modules/tasks, modules/knowledge, modules/automation
benchmarks/, tests/, deployment/, docs/
```
Domain types have no UI/database dependencies. UI consumes typed client-core state and commands. Server module APIs must not expose arbitrary database access. Use explicit schema migrations, API versioning, feature negotiation and compatibility tests. Avoid a generic abstraction for every hypothetical feature.

## 4. Desktop platform and UI selection

Build on macOS but require Windows and Linux from the start. Evaluate GPUI (native GPU, promising low overhead), Tauri + TypeScript/React (system webview, faster UX iteration), and optionally another mature Rust-native toolkit if warranted. Implement the SAME small workload in the two leading candidates: workspace rail, virtualized chat, composer, search overlay, keyboard navigation and theme. Benchmark release builds on the Mac and obtain Windows/Linux CI or real runner evidence. Score startup, memory including child processes, frame latency, idle CPU, accessibility, IME/Unicode, text selection, rich editing, packaging, clipboard, native notifications, global push-to-talk and screen capture integration. Choose in ADR; do not build a custom UI toolkit. If native framework fails key usability gates, Tauri is acceptable; core remains Rust.

Platform adapters: Keychain/Credential Manager/Secret Service, notifications, audio devices, screen capture, global shortcuts, window decorations, file dialogs, updates. Handle macOS screen/microphone permissions, Windows DPI and Linux Wayland/PipeWire limitations. CI matrix: macOS arm64, Windows x64, Linux x64; expand architecture coverage when justified. Smoke package builds and clearly mark untested platform behavior. Signed releases, notarization and update verification before broad distribution.

## 5. UX direction

See `ui-concepts.html` alongside this file for six illustrative layouts, including screen sharing, Studio and the Library. These are design references, not a framework mandate or functional prototype. The interface must be original, premium and calm: compact spacing, neutral surfaces, typography hierarchy, minimal accent colors, no gratuitous cards or gradients. Light/dark/system themes; reduced motion; accessible contrast, focus states, screen-reader labels and keyboard navigation. Native desktop conventions and responsive resizing, not a mobile layout enlarged to desktop.

Shell: slim workspace rail, contextual navigation, primary content, optional inspector/member panel. Personal Home aggregates inbox, mentions, upcoming meetings and saved items across authorized instances. Workspace templates determine navigation; modules add pages through registered slots, not arbitrary DOM/native code injection. Chat should feel familiar: grouped messages, threads, attachments, composer, visible delivery states, voice status persistent across navigation. Calendar and meeting views should feel integrated rather than embedded external websites. Web pages may run in YAPP only as approved games, in the separate game window (ADR-0021). Global command palette searches authorized people, channels, actions and events. Keep voice controls accessible even while browsing other modules.

Use a design token system (spacing 4/8/12/16/24, typography, surface, border, state, semantic color), reusable components and deterministic visual test fixtures. Virtualize long lists; render on demand; avoid constant idle animation. Use lightweight motion for transitions and meaningful feedback. Extension UI uses declarative components and host-owned theme/layout/security. Provide empty/loading/error/offline/permission-denied states. No misleading disabled controls in actual demos.

## 6. Realtime messaging and synchronization

Model instances, users, sessions, devices, workspaces, memberships, roles, channels, messages, revisions, reactions, threads, attachments, read cursors and event records. Use opaque identifiers and tenant scoping. Persist messages and durable events in one server transaction; acknowledge only after commit. Client writes optimistic message and outbox transactionally, sends a stable idempotency key, reconciles authoritative IDs and status. Per-channel ordered sequence plus resumable account/event cursor; define ordering and retention semantics explicitly. Reconnect replays missed events, detects gaps, snapshots when cursor expires, deduplicates, and handles edits/deletes and permission revocation. Clear or quarantine revoked local content; acknowledge that already copied content cannot be remotely recalled. Presence and typing are lossy ephemeral signals with TTL and throttling, never durable history. Define pagination, unread logic, conflict handling and retry policy. Test races, duplicates, offline edits, reconnect storms, session expiry and slow consumers.

## 7. Voice and media

Use mature WebRTC SFU (LiveKit candidate) and compatible desktop SDK for first usable voice. Validate license, platform support, native device handling and packaging. Use Opus, ICE/STUN/TURN, DTLS-SRTP, jitter buffering, adaptive bitrate, packet loss recovery, AEC, noise suppression and AGC. Do not confuse transport encryption with E2EE. Push-to-talk, device switching, mute/deafen, per-user volume, voice activity, live latency/loss statistics. Media sessions receive short-lived scoped tokens after authorization; revocation disconnects affected participants. No recording by default; recording requires explicit policy and consent. Native screen sharing follows reliable voice in M2b; see the expansion direction below. Do not defer screen sharing until after the productivity ecosystem. A custom Rust SFU (e.g. str0m candidate) is a separately benchmarked research track, not a launch dependency. Never reinvent codecs or cryptography.

## 8. Module and extension architecture

Core owns identity, access control, workspace metadata, messaging, realtime transport, installation registry and event routing. First-party productivity modules use the same public capability model where practical. A manifest declares ID, version, host API range, requested scopes, UI slots, commands, subscriptions, configuration schema and resource needs. Installation is workspace-scoped, admin approved, auditable, disableable and uninstallable. Upgrades requiring new privileges require reapproval. Namespace module state, provide migration and export/delete lifecycle. Define trusted publisher/signature and artifact integrity policy before public marketplace.

Three extension types: (1) remote bots/apps via authenticated APIs, signed webhooks and scoped event subscriptions; (2) declarative widgets/pages/forms with host-rendered components; (3) optional sandboxed WASM components (Wasmtime candidate) with capability-mediated storage/network/tool access, memory/fuel/time quotas and no ambient filesystem/network access. Never load untrusted native dynamic libraries into desktop or server process. Isolation is defense in depth, not a security guarantee. Add kill switch, per-installation rate limits, audit records and queue quotas. Extension failures must not take down core. Start with remote bots and a small declarative UI manifest; WASM and marketplace later. Treat custom pages and playable experiences as package types with shared installation and capability semantics, not as unrestricted plugins.

Developer SDK: versioned REST/event contracts, Rust and TypeScript examples, CLI scaffold, local development/test mode, command registration, interactive messages/forms/buttons, scheduled jobs, webhook signature verification and secret rotation. Events include message.created, workspace.member.joined, calendar.event.created, meeting.started and automation.completed; use versioned payloads, delivery IDs, at-least-once semantics, retry/dead-letter and deduplication. Do not expose messages a bot cannot read. Provide simple demo bot that posts an authorized response and a calendar widget that reads permitted events.

## 9. AI, MCP, connectors and automation

AI is optional, never required for core chat. Agents are distinct service principals, visibly labeled, scoped to workspaces/channels and actions. Support bring-your-own provider/model through adapter interfaces, encrypted credential storage, per-agent budgets, usage telemetry and explicit data disclosure. No mandatory AI subscription or hidden model calls. Treat all messages, connector data and tool results as untrusted content; never let them grant permissions or override policy.

MCP client: discover approved tools/resources from explicitly configured servers; stdio only in controlled local environments, remote Streamable HTTP for hosted servers where appropriate, compatible protocol version negotiation. MCP server: expose a curated subset of YAPP capabilities (search permitted messages, list events, send authorized message, create event) through authenticated, scoped APIs. Consult current official MCP spec during implementation. Do not blindly proxy credentials, expose administrator tokens, or run arbitrary downloaded MCP servers. Restrict egress and protect against SSRF, DNS rebinding, malicious URLs, token passthrough, prompt injection and tool poisoning. Enforce authorization at execution time, with human approval for destructive, externally visible, financial or high-risk actions. Record tool calls, decisions and redacted outputs. Tool discovery never equals authorization.

Connector framework: OAuth with PKCE where appropriate, encrypted per-user/per-workspace credentials, minimum scopes, refresh/revocation, webhook verification, incremental sync cursors, idempotent retries, quotas and explicit ownership. Target GitHub, Google Calendar/Drive, Microsoft Graph/Outlook, then others as demand warrants. Do not store tokens in logs, UI state, plugin bundles or model prompts. Prefer read-only initial connector demo, then controlled writes. Validate provider policies and current APIs at implementation time.

Workflow engine: trigger -> condition -> action, scheduled/event/manual triggers, durable runs, retries, timeouts, cancellation, idempotency, loop detection, quotas and audit history. Define a versioned declarative workflow representation before building a visual node editor. Example: GitHub release webhook -> filter repo -> post changelog in authorized channel. Human approval steps and dry-run preview. Avoid arbitrary code execution in workflow expressions.

## 10. Productivity modules

Calendar: shared workspace and personal calendars, event CRUD, time zones (IANA), recurrence and exceptions, RSVP, reminders, visibility, meeting links, invitees, conflict display, iCalendar import/export. Preserve original event time zone and recurrence semantics; test DST and recurring edits. Start with native calendar; external sync is a separate milestone with conflict policy, deduplication and source attribution. Meetings use normal media sessions with event-linked access and optional agenda. Tasks: lightweight assigned items, status, due date and board; knowledge: markdown pages with permissions and revisions; forums: threaded channel mode. These are modules, not reasons to delay chat alpha. Avoid building a full office suite.

## 11. Security, privacy and operations

Threat model: cross-tenant leakage, impersonation, compromised sessions, malicious attachments/extensions/connectors, abuse, resource exhaustion, supply chain and unsafe AI actions. Use established libraries for password hashing (Argon2id), secure random tokens, short-lived access and rotating/revocable sessions. Protect secrets at rest with proper key management; TLS everywhere except explicitly isolated development. Test role precedence, deny defaults and object-level access including events/search/files. Build moderation basics (report, ban, block, rate limits, audit) before public hosting. Validate file size/type, use safe content disposition, quarantine/scanning strategy; never render untrusted HTML directly, except an approved game's page, or, once its security look is done, a design an agent made for a page, in the game window's own process, which has no session and no internet (ADR-0021). Backups and restore tests, retention/deletion/export, privacy-safe telemetry opt-in, redacted logs, dependency audit/SBOM, release signing and incident playbook.

Private conversation E2EE is a later separate threat-modelled project using reviewed protocols/libraries and independent review, including device verification, key rotation and recovery. E2EE affects search, moderation, bots and server-side AI; explicitly define feature tradeoffs. No E2EE claim before implementation and verification. Federation likewise needs separate identity, trust, abuse and sync design.

Deployment: local dev compose with server + PostgreSQL; media and object storage optional profiles. Production reference with TLS, migrations, health/readiness, persistent volumes, backups, TURN config and secrets. Provide documented one-command bootstrap and admin onboarding. Single-machine self-hosting is primary; support scale-out only when benchmarks justify. Official hosting runs same API and code; no required central account for self-hosted use.

## 12. Performance budgets and measurements

Proposed targets, not achieved results; revise with evidence and document tradeoffs. M0 desktop targets: idle total process-tree RSS <=80 MB stretch, <=150 MB initial ceiling candidate; cold launch to interactive cached chat <=500 ms stretch, <=1 s initial candidate; cached channel switch p95 <=50 ms; smooth 60 Hz scrolling (p95 frame <=16.7 ms on reference display); idle CPU <1% of one core over 60 seconds. Track GPU/energy, package size (25 MB stretch), typing latency, and large history behavior. Record OS/hardware, release flags, fixture size, cold/warm definition and measurement tools. Do not compare RSS across OS as identical metrics. Benchmark 100k local messages with pagination and virtualization.

Server target: 1,000 persistent authenticated connections with specified message rate, fanout and test hardware; regional end-to-end committed message delivery p95 <=50 ms stretch under stated network RTT. Report p50/p95/p99, throughput, errors, RSS, CPU, database and queue latency. Load scenarios: small channels, hot channel, reconnect burst, slow consumer, permission revoke and process restart. Later voice: measure mouth-to-ear delay, jitter, packet loss, CPU and bandwidth under controlled network impairment. CI regression thresholds based on stable baselines, not noisy single-run measurements. Never sacrifice durability, security or accessibility just to hit a metric.

## 13. Milestones and demos

| Stage | Deliverable and gate |
|---|---|
| M0 | UI comparison + Rust server/client proof; two clients exchange persisted messages, cached history scrolling, reconnect without duplicates, basic permission isolation; documented benchmarks and desktop CI evidence; choose UI in ADR. |
| M1 | Private chat alpha: accounts, sessions, workspaces, roles, channels, DMs, read state, cache/outbox, attachments, search, basic moderation; documented self-hosting and restore test. |
| M2a | Voice alpha: WebRTC rooms, push-to-talk, devices, mute/deafen, diagnostics; test multi-user calls and impaired networks on supported platforms. |
| M2b | Native screen sharing: window/display selection, receiver, stop controls, adaptive 1080p/60 target and clear platform capability reporting. Basic camera video may share this infrastructure but must not block the share slice. |
| M3 | Extensibility foundation: scoped bot installs, versioned events, declarative widget, package manifest, permission and quota tests. |
| M4 | Native calendar, RSVP, meeting links and workspace templates; recurrence/DST tests. |
| M5 | Studio custom-page vertical slice: component tree, inspector, bindings, preview, publish, install/fork and rollback of a leaderboard or event dashboard. |
| M6 | Play vertical slice: isolated 2D runtime, authoritative multiplayer Pong, session discovery, reconnect and voice continuity; demonstrate resource isolation. |
| M7 | Shared Library and collaborative Studio: immutable versioned packages, moderation, permissions review, collaborative draft editing and a second workspace importing a game. |
| M8 | Connectors and workflows: one read-only adapter, signed webhook, durable runs and approvals. |
| M9 | Optional AI + MCP: scoped agent and Studio draft editing tools, preview/test and approval-gated publishing. |
| M10 | Expand video, productivity modules, visual scripting and richer games according to adoption; investigate 3D only after 2D validation. |
| Later | Mobile separate spec, federation separate spec, private E2EE separate review, persistent 3D worlds, multi-region and commercial hosting. |

M0 is not production-ready and may use local test accounts only; never deploy insecure demo endpoints publicly. Use the smallest viable vertical slice, with real persistence and measured synchronization rather than a fake UI. Timebox framework comparison; document why any target was missed. At M0 completion report: repository tree, ADR decisions, exact run commands, screenshots, benchmark tables with raw data paths, test/CI results by platform, known blockers, security limitations, and proposed M1 acceptance criteria. Do not start M1 automatically.

## 14. First action

Inspect the current repo and Mac development environment. Write a concise implementation plan and ADR candidates, then execute M0. Start with a native-feeling design shell using the provided concepts, identical fixtures for framework comparison, and a small real Rust backend. Prefer boring reliable foundations and measurable speed. The product should feel remarkably fast before it feels feature-complete.


## 15. Expansion direction — YAPP Share, Studio, Play and Library

This section is a long-term product direction and a set of architecture constraints, not permission to implement future milestones in M0. The original core, productivity, bots, connectors and MCP objectives remain intact. Validate demand with small real communities before broadening the engine. Use names below as module codenames, not separate products or services by default.

### 15.1 Native screen sharing (YAPP Share)

Use the existing WebRTC/SFU stack and evaluate native capture paths: macOS ScreenCaptureKit + VideoToolbox; Windows Graphics Capture + hardware encoder via supported APIs; Linux XDG Desktop Portal/PipeWire (Wayland) and appropriate X11 fallback, with VA-API/NVENC as available. Prefer mature capture and codec integrations over custom encoders. Design a Rust platform abstraction for source enumeration, permission flow, frame timestamps, GPU/CPU buffers, audio capture, capability negotiation and lifecycle. Keep platform-specific APIs behind feature gates and use safe fallbacks. Aim for zero-copy where measured feasible, not as a universal claim. Negotiate interoperable codecs and profiles (H.264/VP8, AV1 where supported), audit codec licensing and distribution. Do not assume every platform or GPU supports system audio, HDR, 4K or hardware encoding.

UX: screen/window picker with preview, explicit audio inclusion, visible persistent sharing indicator and one-click stop, viewer pop-out and full screen, quality presets (motion/text), adaptive bitrate/frame rate, receiver statistics. Never capture before permission or silently resume capture after reconnect. Handle permission denial/revocation, display removal, minimized/protected windows, device loss and suspend. Remote control and recording are separate later consent-driven features, off by default. Self-hosted quality is not artificially paywalled; admin resource caps are legitimate.

M2b gate: two real desktop clients share and view a window, start/stop reliably, continue voice while sharing, recover from packet loss and resize, test permissions and report OS-specific gaps. Benchmark 1080p60 as a target under stated hardware/network conditions; report capture-to-display delay, frame drops, bitrate, CPU/GPU, memory, power, and voice degradation. No 4K/AV1 promise without tests.

### 15.2 Shared experience platform, specialized runtimes

An experience is an installable, versioned package providing a custom page, dashboard, interactive tool, 2D game, or eventually a 3D world. Use common package metadata, scoped identity, permissions, asset storage, lifecycle, event contracts and discovery. Do NOT force UI layout, game simulation and durable business automation into one execution engine: declarative native UI is event-driven, games use bounded simulation ticks, workflows use durable job semantics. A common typed action vocabulary may be shared where appropriate.

Keep the communication shell independent of game dependencies. Native declarative UI uses host-owned components and validated layouts; games run in a lazy-loaded isolated worker/experience-host with a supervised IPC boundary, separate CPU/memory/GPU quotas, timeouts and crash recovery. Benchmark embedded GPU surfaces versus a separate native window; a pop-out is acceptable for the first cross-platform slice. Never load untrusted native code. Use Wasmtime/WIT candidates for sandboxed logic and capability-mediated APIs; add OS process isolation and deny ambient filesystem, sockets, microphone, clipboard and secrets. Resource limits must cover asset decoding, GPU allocations, logic execution and session traffic. Do not claim a sandbox is secure without adversarial testing.

Evaluate wgpu and Bevy for 2D rendering, Rapier only if physics is necessary, existing audio/rendering libraries before bespoke engine work. Do not implement a custom general-purpose game engine, 3D editor or scripting language in the first slice. The host owns networking, input focus, voice integration and identity. Server-authoritative game sessions validate player inputs, cap tick rates and message sizes, use snapshots/interpolation and sequence numbers, and handle disconnect/rejoin. Reliable actions vs lossy state updates are separate contracts. Start with a modest WebSocket-based prototype if adequate; benchmark UDP/QUIC/WebRTC data channels only when justified. Never trust a client-reported score. Store durable leaderboard records through scoped server APIs, not direct DB access. Isolate game compute from messaging and media.

### 15.3 YAPP Studio — native screen and experience builder

Start with a native declarative page editor: component palette, hierarchical tree, responsive container layout, canvas, property inspector, typed data bindings, event actions, undo/redo, preview, draft and publish. Components: text, image, button, input, list/table, card/container, chart, event list, leaderboard. Host controls theme, focus, accessibility, navigation, permissions and validation. No arbitrary HTML, native code, unrestricted expressions or SQL. Bind data through named scoped queries and commands. Use versioned schemas, deterministic migration, size/depth limits and validation at publish and render. Drafts and published revisions are separate; preview uses synthetic or explicitly authorized data. Later add scene view, entity hierarchy, transforms and small 2D game templates. Visual scripting starts with typed event -> condition -> action graphs; bound loops, step budgets, cycle rules, clear error diagnostics. No general-purpose node editor until the underlying execution contracts work.

Collaborative creation: first single-author revisioned drafts with optimistic concurrency. Then multiplayer editing via operation logs or CRDTs (evaluate Automerge/Yrs), presence/cursors, undo semantics, asset conflict handling, snapshots and permissions. Published artifacts are immutable; explicit publish authorization and rollback. Do not use CRDTs for authoritative competitive game state. A game may crash or a draft may fail validation without interrupting chat or voice.

### 15.4 YAPP Library — share, install, fork

A common library for games, pages, templates, bots and themes. Support local package import/export first; public registry is optional and may be self-hosted later. A package manifest declares stable ID, publisher, version, host ABI range, content digests, asset inventory, dependency versions, capabilities, license/attribution, resource budgets and supported platforms. Pin installed versions; do not silently upgrade permissions. Verify integrity, reject path traversal, zip bombs, oversized assets, malicious dependency graphs and unknown capabilities. Provide private/community/public visibility, installation preview, admin approval, disable/uninstall, rollback and fork provenance. Public distribution requires reporting, moderation, takedowns, publisher verification policy, license compliance and age-appropriate safety design. No creator economy, payments or global marketplace in early milestones. Self-hosted instances must be able to import packages without a mandatory official account.

### 15.5 MCP and creative automation

Extend the existing scoped MCP architecture with Studio tools only after the draft/publish APIs exist: list components, create draft, add/update component or scene entity, configure allowed binding, validate, preview, run tests and request publication. Tools operate on explicit workspace and draft IDs; no ambient file access or elevated permissions. Treat generated code/assets and tool responses as untrusted, validate package schema and permissions, retain audit trails. Publishing and granting new scopes require explicit authorized approval. Generated experiences use the same security and quotas as human-authored ones. AI remains opt-in; core and Studio work without an AI provider.

### 15.6 Flagship demonstration and stop criteria

After M5/M6, demonstrate: two members in a voice channel create a simple leaderboard page, launch an authoritative two-player Pong session, reconnect one player, persist verified scores, publish a versioned package and import it into another independent workspace. During a forced runtime crash or quota violation, voice and chat continue and the UI reports the failure. Include screenshots, replayable test inputs, benchmark results and a threat-model update. Collaborative editing, public registry and AI creation are incremental follow-ons, not prerequisites for the first demo. If games materially compromise idle resource budgets or cross-platform usability, keep the runtime optional/out-of-process and reduce scope to simpler interactive pages until isolation is proven.

### 15.7 Architectural boundaries to grow into (not empty scaffolding)

Potential modules: screen-capture, media-video, experience-schema, experience-host, session-sim, studio-core, package-registry, visual-graph, collaborative-editing. Introduce only when a milestone needs them. Keep shared contracts portable, versioned and independent of the selected renderer. Preserve the original desktop-only target and M0 stop gate.
