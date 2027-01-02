#!/usr/bin/env bash
# Offline checks for deployment/hetzner (beta slice 1): nothing here touches the network
# or any cloud account. Run by scripts/check.sh; takes about a second.
#
# Always: shell syntax, the cloud-init YAML and its placeholders, the firewall rules
# (only the ports ADR-0017 allows, never SSH), the units (backups apart from the
# server), how long logs stay, the Caddyfile (no credentials or LiveKit passes in logs), that nothing on the
# server prunes backups, and the tests in tests/. When installed, also: shellcheck, `caddy validate`, and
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
umask_mode=$(stat -c %a "$tmp/user-data.yaml" 2>/dev/null || stat -f %Lp "$tmp/user-data.yaml")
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

units = {"yapp-server": "yapp", "yapp-bots": "yapp-bots", "livekit": "livekit", "yapp-backup": "yapp-backup",
         "yapp-games-word": "yapp-games"}
for name, user in units.items():
    u = open(f"systemd/{name}.service").read()
    assert f"User={user}\n" in u and "NoNewPrivileges=true" in u and "ProtectSystem=strict" in u, name
server = open("systemd/yapp-server.service").read()
assert "--bind 127.0.0.1:7171" in server
inaccessible = re.search(r"^InaccessiblePaths=(.*)$", server, re.M)
assert inaccessible and {"/etc/yapp/backup", "/var/lib/yapp-backup", "/var/lib/yapp-predeploy"} \
    <= set(inaccessible.group(1).split()), "the server must never see the backup's credentials or root's copies (T50)"
assert "UMask=0027" in server, "uploads must stay readable by the backup's group, by nobody else"
assert re.search(r"^LimitNOFILE=65536$", server, re.M) and re.search(r"^MemoryMax=\d+%$", server, re.M), \
    "the server may hold many sockets, and only its share of the memory"
# The official bots (T94): the server on this machine, a key and nothing else.
bots = open("systemd/yapp-bots.service").read()
for line in ("IPAddressDeny=any", "IPAddressAllow=127.0.0.1", "RestrictAddressFamilies=AF_INET AF_INET6",
             "MemoryMax=192M", "OOMPolicy=continue", "CPUQuota=20%", "PartOf=yapp-server.service", "WantedBy=yapp-server.service"):
    assert f"\n{line}\n" in bots, f"yapp-bots.service lacks {line}"
assert "EnvironmentFile" not in bots and "ReadWritePaths" not in bots, "the bots get no settings and write nothing"
key = "Environment=YAPP_BOTS_KEY_FILE=/run/yapp-bots/key\n"
assert key in bots and key in server, "both processes name one key file"
assert "ReadWritePaths=/var/lib/yapp -/run/yapp-bots\n" in server, "a server without the bots' folder still starts"
assert "\nd /run/yapp-bots 2750 yapp yapp-bots -\n" in open("systemd/yapp-bots.conf").read(), \
    "only the server writes the key, only the bots' group reads it"
for script in ("box/deploy.sh", "box/rollback.sh"):
    s = open(script).read()
    assert s.index("\ninstall_bots_unit ") < s.index("\nsystemctl restart yapp-server"), \
        f"{script} brings the bots' unit before the restart that starts them"
    assert 0 < s.index("\ninstall_server_unit ") < s.index("\nsystemctl restart yapp-server"), \
        f"{script} installs the release's unit before restarting"
# The word about games: it asks anybody's GitHub, so it sees nothing of the server's.
word = open("systemd/yapp-games-word.service").read()
assert "EnvironmentFile" not in word and "LoadCredential" not in word, "the word about games needs no secret"
hidden = re.search(r"^InaccessiblePaths=(.*)$", word, re.M).group(1)
assert all(f"-{path}" in hidden.split() for path in ("/var/lib/yapp", "/etc/yapp/yapp.env", "/etc/yapp/backup")), hidden
assert re.search(r"^ReadWritePaths=(-/srv/[a-z-]+/games ?)+$", word, re.M), "it writes its own folder and no other"
# Logs hold IP addresses: 14 days, and only closed files are ever deleted (T54).
journald = open("systemd/journald-yapp.conf").read()
assert "\nMaxRetentionSec=14day\n" in journald and "\nMaxFileSec=1day\n" in journald, \
    "journald closes a file every day and deletes it after 14"
assert "journald.conf" not in text, "one place says how long journald keeps: systemd/journald-yapp.conf"
cleaning = open("box/setup-cleaning.sh").read()
for what in ("journald-yapp.conf", "rsyslog.service", "log_destination = 'syslog'", "enable --now yapp-clean-old.timer"):
    assert what in cleaning, f"setup-cleaning.sh lacks {what}"
assert re.search(r'if \[ "\$\{MACHINE_LOGS_14_DAYS:-\}" = yes \]; then "\$here/box/setup-cleaning.sh" --machine-logs\n'
                 r'else "\$here/box/setup-cleaning.sh"; fi', open("box/setup.sh").read()), \
    "a new server cleans from the start, its logs only with a yes"
clean = open("systemd/yapp-clean-old.service").read()
assert "ExecStart=/opt/yapp/current/deployment/hetzner/box/clean-old.sh\n" in clean \
    and "ProtectSystem=strict" in clean and "PrivateNetwork=true" in clean \
    and "\nReadWritePaths=-/var/lib/yapp-predeploy\n" in clean, "it deletes copies, and logs only when asked for"
assert "\nRuntimeDirectory=yapp-clean-old\nRuntimeDirectoryMode=0700\nRuntimeDirectoryPreserve=yes\n" in clean, \
    "only root can hold the cleaning's lock"
print("  units: ok")

# Nothing on the server prunes, deletes or compacts backups: only the founder's Mac does
# (prune-backups.sh), with a key no server holds (T49).
for f in __import__("glob").glob("box/*.sh"):
    code = "\n".join(l for l in open(f).read().splitlines() if not l.lstrip().startswith("#"))
    for word in ("prune", "delete", "compact"):
        assert not re.search(rf"\bborg\b[^\n]*\b{word}\b", code), f"{f} runs borg {word}"
print("  no pruning on the server: ok")

def code(path):
    return "\n".join(l for l in open(path).read().splitlines() if not l.lstrip().startswith("#"))

# `stat -f` on GNU means filesystem status, prints, and fails: GNU's `-c %a` goes first.
for f in __import__("glob").glob("*.sh") + __import__("glob").glob("box/*.sh") + ["check.sh"]:
    for line in code(f).splitlines():
        if re.search(r"\bstat -f ", line):
            assert "stat -c" in line and line.index("stat -c") < line.index("stat -f"), f"{f}: {line.strip()}"

deploy = code("box/deploy.sh")
assert "--no-same-owner --no-same-permissions" in deploy and "chown -R root:root" in deploy, \
    "a release is unpacked as root's, never as the archive's owners"
assert re.search(r'mktemp -d "\$releases/', deploy) and 'mv "$tmp/tree" "$dest"' in deploy, \
    "a release is unpacked aside and moved in only when complete"
assert '"$dest/.sha256"' in deploy and '> "$tmp/tree/.sha256"' in deploy, \
    "a release already here is used only if it came from the same SHA-256"
assert "is-active" not in deploy, "the pre-deploy backup must not depend on the server running"
assert "/RELEASE" in deploy and "/RELEASE" in code("box/rollback.sh"), \
    "a pre-deploy backup records its release, and rollback checks it"
restore = code("box/restore-backup.sh")
assert "[ -L /opt/yapp/current ]" in restore and '"$safe/scripts/restore.sh"' in restore, \
    "restore runs a copy of restore.sh that `yapp` can read"
assert "extract --stdout" in restore and "export-tar" in restore and not re.search(r"borg\.sh\" extract \"::", restore) \
    and "chown yapp-backup" not in restore, \
    "the archive streams into root's directory; it is never unpacked where root would follow its paths"
rollback = code("box/rollback.sh")
for name, text in (("deploy", deploy), ("rollback", rollback)):
    assert "/var/lib/yapp/pre" not in text and "predeploy_dir_is_roots" in text, \
        f"{name}: pre-deploy backups only in root's checked directory (T50)"
assert "predeploy_has_no_links" in deploy and "predeploy_has_no_links" in rollback, \
    "root never trusts a pre-deploy backup with links in it"
assert "install -o root -g root -m 0600 /dev/stdin \"$new_backup/RELEASE\"" in deploy, "RELEASE is written by install"
assert "runuser -u yapp --" not in deploy, "the pre-deploy backup runs as yapp-backup, not the server's user"
# The old pre-deploy copy goes only once the new one is complete; a re-deploy of the
# current release keeps it; copies are kept per release, the previous one's included.
made = deploy.index('"$scripts/backup.sh"')
assert deploy.index('rm -rf -- "${predeploy:?}/$under"') > made and deploy.index('mv "$new_backup" "$predeploy/$under"') > made, \
    "the old pre-deploy backup is replaced only after the new one is complete"
for line in deploy[:made].splitlines():
    if "rm -rf" in line and not line.lstrip().startswith("trap "):
        assert "-name '.new.*'" in line, f"before the backup, only unfinished .new.* copies are deleted: {line.strip()}"
assert '"$predeploy/$under.migration"' in deploy and '! -name "$keep_previous.migration"' in deploy, \
    "which migration a copy ended with is kept beside it"
assert '[ "$current" = "$dest" ]' in deploy and '! -name "$keep_previous"' in deploy, \
    "a re-deploy keeps the backup; the previous release's copy is kept"
assert 'backup="$predeploy/$(basename "$previous")"' in rollback, "rollback takes the copy made under the release it goes back to"
# rollback --restore: nobody else connected, and no backup running, before anything stops.
stop_server = rollback.index("systemctl stop yapp-server")
assert rollback.index("pg_stat_activity") < stop_server and rollback.index("systemctl stop yapp-backup.timer yapp-backup.service") < stop_server, \
    "rollback checks sessions and stops backups before stopping the server"
assert "systemctl start yapp-backup.timer" in rollback, "rollback starts the backup timer again"
# Uploads still arriving are no backup's business, and a changed file is a warning.
backup_sh = code("../../scripts/backup.sh")
assert "--exclude=./objects/incoming" in backup_sh and '--exclude "$data/objects/incoming"' in code("box/backup-nightly.sh"), \
    "objects/incoming (storage.rs's staging) stays out of backups"
assert re.search(r'root\.join\("incoming"\)', open("../../apps/server/src/storage.rs").read()) \
    and 'data_dir.join("objects")' in open("../../apps/server/src/main.rs").read(), \
    "the server stages uploads in <data>/objects/incoming, as the backups assume"
# The two-step key opens the secrets in the dump: never in the same backup.
assert "--exclude=./two-factor.key" in backup_sh and '--exclude "$data/two-factor.key"' in code("box/backup-nightly.sh") \
    and 'KEY_FILE: &str = "two-factor.key"' in open("../../apps/server/src/two_factor/sealed.rs").read(), \
    "the two-step key (two_factor/sealed.rs) stays out of backups"
assert "YAPP_TWO_FACTOR_KEY_FILE=/var/lib/yapp/two-factor.key" in code("box/setup.sh"), \
    "the server keeps its two-step key outside the data directory the backups read"
release = open("../../.github/workflows/server-release.yml").read()
assert 'chmod 0755 "$stage"' in release and "--owner=0 --group=0 --numeric-owner" in release, \
    "the release archive is root's and readable"
# One asset per architecture setup.sh and deploy.sh support.
for arch, runner in (("x86_64", "ubuntu-24.04"), ("aarch64", "ubuntu-24.04-arm")):
    assert re.search(rf"- arch: {arch}\n\s+runner: {runner}\n", release), f"the release builds {arch} on {runner}"
print("  deploy, rollback, restore, release: ok")

# Only set-names.sh writes the names: it never loses one that is served (names-test.sh).
setup = code("box/setup.sh")
assert "site.env" not in setup and "/etc/caddy/Caddyfile" not in setup, "setup.sh leaves the names to set-names.sh"
assert setup.index('set-names.sh" "$site" --check') < setup.index("apt-get"), "a wrong site.conf is refused before anything changes"
assert setup.index("systemctl daemon-reload") < setup.rindex('set-names.sh" "$site"'), "Caddy restarts with its drop-in loaded"

caddy = code("Caddyfile") + "\n" + code("Caddyfile.updates")
assert re.search(r"servers \{\s*timeouts \{\s*read_header \d+s\s*idle \d+m\s*\}\s*\}", caddy), \
    "Caddy drops connections that send no request"
assert "log_credentials" not in caddy, "Caddy must keep redacting credentials in logs"
glob_opts = re.search(r"\A\{\n(.*?)\n\}$", caddy.lstrip("\n"), re.S | re.M).group(1)
snippet = re.search(r"^\(access_log\) \{\n(.*?)\n\}$", caddy, re.S | re.M).group(1)
# What an address loses before it is logged, in the access logs and in Caddy's default
# logger, which log_skip doesn't reach (its errors, e.g. a 502 while the server is down).
URI = re.compile(r"format filter \{[^}]*?request>uri regexp `([^`]+)` (\S+)\n")
filters = [URI.search(part) for part in (re.search(r"log default \{(.*)", glob_opts, re.S).group(1), snippet)]
assert all(filters) and filters[0].groups() == filters[1].groups(), \
    "both kinds of log take the same out of an address"
def logged(address):
    pattern, value = filters[0].groups()
    return re.sub(pattern, lambda m: value.replace("$1", m[1] or "").replace("$2", m[2] or ""), address)
ID, OTHER = "01900000-0000-7000-8000-00000000000a", "0190ABCD-0000-7000-8000-00000000000B"
for address, kept in (
    # Whom somebody blocks, waves to, looks up, watches or takes off (T54, T91).
    (f"/v1/account/blocks/{ID}", "/v1/account/blocks/…"),
    (f"/v1/friends/{ID}", "/v1/friends/…"),
    (f"/v1/friends/{ID}/wave", "/v1/friends/…/wave"),
    (f"/v1/users/{ID}/profile", "/v1/users/…/profile"),
    (f"/v1/voice/terminal/{ID}/watch", "/v1/voice/terminal/…/watch"),
    (f"/v1/voice/terminal/watchers/{ID}", "/v1/voice/terminal/watchers/…"),
    # Every id, in every form the server takes one.
    (f"/v1/workspaces/{ID}/members/{OTHER}/role", "/v1/workspaces/…/members/…/role"),
    (f"/v1/channels/{ID.replace('-', '')}/typing", "/v1/channels/…/typing"),
    (f"/v1/friends/{ID.replace('-', '%2D')}", "/v1/friends/…"),
    (f"/v1/friends/{OTHER.replace('-', '%2d')}/wave", "/v1/friends/…/wave"),
    ("/v1/friends/" + "".join(f"%{ord(c):02x}" for c in ID) + "/wave", "/v1/friends/…/wave"),
    ("/v1/friends/" + "".join(f"%{ord(c):02X}" for c in OTHER), "/v1/friends/…"),
    (f"/v1/friends/%7B{ID}%7D", "/v1/friends/%…%7D"),
    # Query strings: passes into calls, what people search for (T54).
    ("/rtc?access_token=SECRET", "/rtc?…"),
    (f"/v1/channels/{ID}/messages?before_seq=4&q={ID}", "/v1/channels/…/messages?…"),
    # Secrets in the path: invites, webhooks, passkey pages (T52, T72, T97), and the names
    # bots give what they keep.
    ("/i/SECRET", "/i/…"),
    ("//i/SECRET", "//i/…"),
    ("https://chat.example.org/i/SECRET", "https://chat.example.org/i/…"),
    ("https://chat.example.org//passkeys/SECRET?q=x", "https://chat.example.org//passkeys/…?…"),
    (f"/v1/hooks/{ID}/yapp_wh_SECRET/github?q=x", "/v1/hooks/…?…"),
    ("/passkeys/SECRET/answer?q=x", "/passkeys/…?…"),
    ("/v1/bot/storage/SECRET%2Fname", "/v1/bot/storage/…"),
    # What says nothing about anyone stays readable, also where it holds such a word.
    ("/v1/passkeys/finish", "/v1/passkeys/finish"),
    ("/v1/account/passkeys/finish", "/v1/account/passkeys/finish"),
    (f"/v1/account/passkeys/{ID}/remove", "/v1/account/passkeys/…/remove"),
    ("/v1/voice/watching", "/v1/voice/watching"),
    ("/v1/gateway", "/v1/gateway"),
    ("/desktop/stable/manifest.json", "/desktop/stable/manifest.json"),
):
    assert logged(address) == kept, f"{address} is logged as {logged(address)}, not {kept}"
for part in (glob_opts, snippet):
    assert "request>headers>Referer delete" in part, "a Referer is an address too (T54)"
    # Location is the whole address again (Caddy's own redirect to https has an invite's code
    # in it), and Content-Disposition a file's name; the next such header has no name yet.
    assert re.search(r"^\s*resp_headers delete$", part, re.M), "no header of an answer is logged (T54)"
for site in ("YAPP_DOMAIN", "MEDIA_DOMAIN", "UPDATES_DOMAIN:updates.invalid"):
    block = re.search(r"^\{\$" + site + r"\} \{\n(.*?)\n\}$", caddy, re.S | re.M).group(1)
    assert "import access_log" in block and not re.search(r"^\s*log\b", block, re.M), \
        f"{site} logs only through the filtered snippet"

# A file is deleted only when the next one starts, so days are kept only if one starts every
# day; a line is up to a day older than its file, and the look for old ones a day apart (T54).
keep = {k: int(v) for k, v in re.findall(r"^\s*roll_(keep|keep_for) (\d+)h?$", snippet, re.M)}
assert re.search(r"^\s*roll_at 00:00$", snippet, re.M), "a log file ends every day, also on a quiet server"
assert keep["keep_for"] / 24 + 2 <= 14, "no line is kept longer than 14 days"
assert keep["keep"] >= 14, "the number of files doesn't cut the days short"

assert "log_skip /i/*" in caddy and "max_size" in caddy
assert "log_skip /v1/hooks/*" in caddy, "webhook URLs carry their token (T72)"
assert "log_skip /passkeys/*" in caddy, "a passkey page's address is a secret (T97)"
assert "log_skip /v1/call-answers" in caddy, "who answers about a call, and when, is nobody's (T171)"
assert re.search(r"handle /v1/media/events \{\s+respond 404\s+\}", caddy), \
    "what LiveKit tells the server isn't taken from the internet (T170)"
assert "reverse_proxy 127.0.0.1:7171" in caddy and "reverse_proxy 127.0.0.1:7880" in caddy
print("  Caddyfile: ok")
PY

if command -v caddy >/dev/null; then
    # With one name, and with an old one beside the new one and a name for updates, as
    # box/set-names.sh writes them.
    # validate opens the log files, so they go to the scratch directory here.
    mkdir -p "$tmp/caddy-logs"
    cp Caddyfile "$tmp/one.caddy"
    cat Caddyfile Caddyfile.updates > "$tmp/two.caddy"
    export ACME_EMAIL=ops@example.org
    for names in one two; do
        case $names in
            one) export YAPP_DOMAIN=chat.example.org MEDIA_DOMAIN=media.example.org ;;
            two) export YAPP_DOMAIN="chat.example.com, chat.example.org" \
                MEDIA_DOMAIN="media.example.com, media.example.org" UPDATES_DOMAIN=updates.example.com ;;
        esac
        sed "s|/var/log/caddy/|$tmp/caddy-logs/|" "$tmp/$names.caddy" > "$tmp/Caddyfile"
        caddy validate --adapter caddyfile --config "$tmp/Caddyfile" >/dev/null 2>&1 \
            || { caddy validate --adapter caddyfile --config "$tmp/Caddyfile"; exit 1; }
        caddy fmt "$tmp/$names.caddy" >/dev/null 2>&1 || { echo "Caddyfile isn't formatted: caddy fmt --overwrite" >&2; exit 1; }
        caddy adapt --adapter caddyfile --config "$tmp/$names.caddy" 2>/dev/null | python3 -c '
import json, os, re, sys
config = json.load(sys.stdin)
# Every logger Caddy ends up with, the default one included, takes the same out of an
# address: what, is tried out above.
logs = config["logging"]["logs"]
two = "UPDATES_DOMAIN" in os.environ
assert "default" in logs and len(logs) == (4 if two else 3), sorted(logs)
expression, value = re.search(r"request>uri regexp `([^`]+)` (\S+)", open("Caddyfile").read()).groups()
for name, log in logs.items():
    fields = log.get("encoder", {}).get("fields", {})
    assert fields.get("request>uri") == {"filter": "regexp", "regexp": expression, "value": value}, \
        f"logger {name} keeps what it should not: {fields}"
    assert fields.get("request>headers>Referer") == {"filter": "delete"}, f"logger {name} keeps the Referer"
    assert fields.get("resp_headers") == {"filter": "delete"}, f"logger {name} keeps the headers of answers"
# Each name leads to its own server, the old one to the same as the new one.
servers = config["apps"]["http"]["servers"].values()
routes = {tuple(r["match"][0]["host"]): json.dumps(r["handle"]) for s in servers for r in s["routes"]}
def leads_to(key, what):
    hosts = tuple(os.environ[key].split(", "))
    assert hosts in routes, f"{hosts} not together in {list(routes)}"
    for word in what:
        assert word in routes[hosts], f"{hosts} must lead to {word}"
leads_to("YAPP_DOMAIN", ["127.0.0.1:7171", "/desktop/", "\"/srv/yapp-updates\""])
leads_to("MEDIA_DOMAIN", ["127.0.0.1:7880"])
if two:
    leads_to("UPDATES_DOMAIN", ["\"/srv/yapp-updates-domain\"", "no-cache"])
assert len(routes) == (3 if two else 2), list(routes)
'
    done
    unset YAPP_DOMAIN MEDIA_DOMAIN UPDATES_DOMAIN ACME_EMAIL
    say "caddy validate and fmt: ok"
else
    say "caddy: not installed, validate skipped"
fi

if command -v systemd-analyze >/dev/null; then
    systemd-analyze verify --man=no systemd/*.service systemd/*.timer 2>&1 \
        | grep -v 'Command .* is not executable\|not found' || true
    say "systemd-analyze: ran"
fi

python3 -B tests/games_word_test.py 2>"$tmp/games" || { cat "$tmp/games" >&2; exit 1; }
say "the word about games: ok"
for t in tests/*-test.sh; do bash "$t" | sed 's/^/  /'; done
