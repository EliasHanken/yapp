#!/usr/bin/env bash
# Local quality gate: formatting, lints, dependency policy, tests.
# Postgres-backed tests need `docker compose -f deployment/compose.dev.yaml up -d`.
# The call engine's LiveKit tests run only with YAPP_TEST_LIVEKIT_URL set (see
# crates/media-livekit/tests/calls.rs), and the impaired-network one also needs
# YAPP_TEST_NETEM_CONTAINER (tests/impaired.rs); otherwise they say they were skipped.
set -euo pipefail
cd "$(dirname "$0")/.."

export DATABASE_URL="${DATABASE_URL:-postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp}"

echo "==> libwebrtc"; scripts/libwebrtc.sh >/dev/null   # fetched once, SHA-256 checked
echo "==> deployment"; deployment/hetzner/check.sh; deployment/self-host/check.sh
echo "==> packaging"; packaging/check.sh   # release files, offline (dry run on macOS)
echo "==> fmt";    cargo fmt --all --check
echo "==> clippy"; cargo clippy --workspace --all-targets --features yapp-desktop/drawing-bench -- -D warnings
echo "==> deny";   cargo deny check
echo "==> licences"; python3 -B scripts/licences_test.py; scripts/licences.py --check
echo "==> test";   cargo test --workspace
echo "check.sh: all passed"
