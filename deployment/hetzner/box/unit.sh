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
