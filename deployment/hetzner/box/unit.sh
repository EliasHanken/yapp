# shellcheck shell=bash
# The server's unit comes with its release: box/deploy.sh and box/rollback.sh install the
# one from the release they switch to, so its limits and its flags always fit the binary.
# Changes of your own belong in a drop-in (`systemctl edit yapp-server`), which this
# leaves alone.
install_server_unit() { # $1: the release's directory
    local from="$1/deployment/hetzner/systemd/yapp-server.service"
    local to="${YAPP_UNITS:-/etc/systemd/system}/yapp-server.service"
    [ -f "$from" ] || { echo "$1 has no yapp-server.service" >&2; return 1; }
    cmp -s "$from" "$to" && return 0
    echo "==> new yapp-server.service"
    install -m 0644 "$from" "$to"
    systemctl daemon-reload
}

# The official bots' unit, from the same release: installed once box/setup-bots.sh has
# made their user, and taken away when going back to a release that has none. Chat never
# waits for bots: whatever fails here is said, and the deploy goes on.
install_bots_unit() { # $1: the release's directory
    local from="$1/deployment/hetzner/systemd/yapp-bots.service"
    local to="${YAPP_UNITS:-/etc/systemd/system}/yapp-bots.service"
    if [ ! -f "$from" ]; then
        [ -f "$to" ] || return 0
        echo "==> no official bots in this release"
        systemctl disable --now yapp-bots || echo "couldn't stop yapp-bots" >&2
        rm -f "$to"
        systemctl daemon-reload || true
        return 0
    fi
    if ! id yapp-bots >/dev/null 2>&1; then
        echo "no official bots here yet: box/setup-bots.sh makes a place for them (README)" >&2
        return 0
    fi
    if ! cmp -s "$from" "$to"; then
        echo "==> new yapp-bots.service"
        install -m 0644 "$from" "$to" && systemctl daemon-reload \
            || { echo "couldn't install yapp-bots.service" >&2; return 0; }
    fi
    # Started by the server's own start, not here.
    systemctl enable yapp-bots || echo "couldn't enable yapp-bots" >&2
}
