#!/usr/bin/env bash
# Local quality gate: formatting, lints, dependency policy, tests.
# Postgres-backed tests need `docker compose -f deployment/compose.dev.yaml up -d`.
set -euo pipefail
cd "$(dirname "$0")/.."

export DATABASE_URL="${DATABASE_URL:-postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp}"

echo "==> fmt";    cargo fmt --all --check
echo "==> clippy"; cargo clippy --workspace --all-targets -- -D warnings
echo "==> deny";   cargo deny check
echo "==> test";   cargo test --workspace
echo "check.sh: all passed"
