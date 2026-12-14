#!/usr/bin/env bash
# Local quality gate: formatting, lints, dependency policy, tests.
# Postgres-backed tests need `docker compose -f deployment/compose.dev.yaml up -d`.
# The call engine's LiveKit test runs only with YAPP_TEST_LIVEKIT_URL set (see
# crates/media-livekit/tests/calls.rs); otherwise it says it was skipped.
set -euo pipefail
cd "$(dirname "$0")/.."

export DATABASE_URL="${DATABASE_URL:-postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp}"

echo "==> libwebrtc"; scripts/libwebrtc.sh >/dev/null   # fetched once, SHA-256 checked
echo "==> fmt";    cargo fmt --all --check
echo "==> clippy"; cargo clippy --workspace --all-targets -- -D warnings
echo "==> deny";   cargo deny check
echo "==> test";   cargo test --workspace
echo "check.sh: all passed"
