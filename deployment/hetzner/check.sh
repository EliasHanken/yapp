#!/usr/bin/env bash
# Offline checks for deployment/hetzner (beta slice 1): nothing here touches the network
# or any cloud account. Run by scripts/check.sh; takes about a second.
#
# Always: shell syntax, the cloud-init YAML and its placeholders, the firewall rules
# (only the ports ADR-0017 allows, never SSH), the units' and Caddyfile's basics, the
# retention tests. When installed, also: shellcheck, `caddy validate`, and
# `systemd-analyze verify` (Linux).
set -euo pipefail
cd "$(dirname "$0")"

say() { printf '  %s\n' "$*"; }

for f in *.sh box/*.sh tests/*.sh; do bash -n "$f"; done
say "shell syntax: ok"

if command -v shellcheck >/dev/null; then
    shellcheck -x -S warning ./*.sh box/*.sh tests/*.sh
    say "shellcheck: ok"
else
    say "shellcheck: not installed, skipped"
fi

# Render the template as the README does, with made-up values, and check the result.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItest ops@example" > "$tmp/ops.pub"
( umask 077; echo "tskey-auth-kTEST-0000" > "$tmp/authkey" )
./render-user-data.sh yapp-1 "$tmp/ops.pub" "$tmp/authkey" "$tmp/user-data.yaml" >/dev/null
umask_mode=$(stat -f %Lp "$tmp/user-data.yaml" 2>/dev/null || stat -c %a "$tmp/user-data.yaml")
[ "$umask_mode" = 600 ] || { echo "rendered user-data must be 0600 (is $umask_mode)" >&2; exit 1; }
say "render-user-data: ok"

RENDERED="$tmp/user-data.yaml" python3 - <<'PY'
import json, os, re, sys

text = open("cloud-init.yaml").read()
assert text.startswith("#cloud-config\n"), "cloud-init.yaml must start with #cloud-config"
placeholders = set(re.findall(r"@@[A-Z_]+@@", text))
assert placeholders == {"@@HOSTNAME@@", "@@OPS_SSH_PUBLIC_KEY@@", "@@TAILSCALE_AUTHKEY@@"}, placeholders
for word in ("tskey-auth-", "BEGIN OPENSSH PRIVATE KEY", "AGE-SECRET-KEY"):
    assert word not in text, f"something secret-looking in cloud-init.yaml: {word}"
try:
    import yaml
except ImportError:
    print("  cloud-init YAML: pyyaml not installed, parse skipped")
else:
    doc = yaml.safe_load(open(os.environ["RENDERED"]).read())
    assert doc["hostname"] == "yapp-1"
    assert doc["users"][0]["ssh_authorized_keys"] == ["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItest ops@example"]
    assert doc["disable_root"] is True and doc["ssh_pwauth"] is False
    sshd = next(f for f in doc["write_files"] if f["path"].startswith("/etc/ssh/"))
    assert "PasswordAuthentication no" in sshd["content"]
    assert "PermitRootLogin no" in sshd["content"]
    print("  cloud-init YAML: ok")

rules = json.load(open("firewall-rules.json"))
allowed = {("tcp", "443"), ("tcp", "80"), ("tcp", "7881"), ("udp", "50000-60000"), ("icmp", None)}
seen = set()
for r in rules:
    assert r["direction"] == "in", r
    key = (r["protocol"], r.get("port"))
    assert key in allowed, f"a port ADR-0017 doesn't allow: {key}"
    seen.add(key)
    port = r.get("port") or ""
    lo, _, hi = port.partition("-")
    if lo:
        assert not (int(lo) <= 22 <= int(hi or lo)), "SSH must never be open to the internet"
        assert not (int(lo) <= 5432 <= int(hi or lo)), "Postgres must never be open"
        assert not (int(lo) <= 7880 <= int(hi or lo)), "LiveKit's API goes through Caddy"
        assert not (int(lo) <= 7171 <= int(hi or lo)), "the YAPP server goes through Caddy"
assert seen == allowed, f"missing rules: {allowed - seen}"
print("  firewall rules: ok")

nft = re.search(r"path: /etc/nftables.conf.*?content: \|\n(.*?)\n  - path:", text, re.S).group(1)
assert "policy drop" in nft and "dport 22" not in nft
assert 'iifname "tailscale0" accept' in nft
print("  host firewall: ok")

for unit, user in (("systemd/yapp-server.service", "yapp"), ("systemd/livekit.service", "livekit")):
    u = open(unit).read()
    assert f"User={user}" in u and "NoNewPrivileges=true" in u and "ProtectSystem=strict" in u, unit
assert "--bind 127.0.0.1:7171" in open("systemd/yapp-server.service").read()
print("  units: ok")

caddy = "\n".join(l for l in open("Caddyfile").read().splitlines() if not l.lstrip().startswith("#"))
assert "log_credentials" not in caddy, "Caddy must keep redacting credentials in logs"
assert "log_skip /i/*" in caddy and "max_size" in caddy
assert "reverse_proxy 127.0.0.1:7171" in caddy and "reverse_proxy 127.0.0.1:7880" in caddy
print("  Caddyfile: ok")
PY

if command -v caddy >/dev/null; then
    YAPP_DOMAIN=chat.example.org MEDIA_DOMAIN=media.example.org ACME_EMAIL=ops@example.org \
        caddy validate --adapter caddyfile --config Caddyfile >/dev/null
    say "caddy validate: ok"
else
    say "caddy: not installed, validate skipped"
fi

if command -v systemd-analyze >/dev/null; then
    systemd-analyze verify --man=no systemd/*.service systemd/*.timer 2>&1 \
        | grep -v 'Command .* is not executable\|not found' || true
    say "systemd-analyze: ran"
fi

bash tests/retention-test.sh | sed 's/^/  /'
