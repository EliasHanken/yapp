#!/usr/bin/env bash
# Fills cloud-init.yaml into out/user-data.yaml for `hcloud server create
# --user-data-from-file` (README, step 4). Runs on the operator's Mac; reads nothing from
# the network. Delete the output once the server exists (the README's next step does).
#
#   deployment/hetzner/render-user-data.sh yapp-1 ~/.ssh/id_ed25519.pub ~/.config/yapp-deploy/tailscale-authkey
#
# The Tailscale key file is the founder's: a ONE-OFF, short-lived key, mode 0600. It is
# never printed; the output is 0600 and git-ignored.
set -euo pipefail

host=${1:?usage: render-user-data.sh HOSTNAME SSH_PUBLIC_KEY_FILE TAILSCALE_AUTHKEY_FILE}
pubfile=${2:?usage: render-user-data.sh HOSTNAME SSH_PUBLIC_KEY_FILE TAILSCALE_AUTHKEY_FILE}
keyfile=${3:?usage: render-user-data.sh HOSTNAME SSH_PUBLIC_KEY_FILE TAILSCALE_AUTHKEY_FILE}
here=$(cd "$(dirname "$0")" && pwd)

[[ $host =~ ^[a-z][a-z0-9-]{0,30}$ ]] || { echo "hostname: lowercase letters, digits, -" >&2; exit 1; }
mode=$(stat -c %a "$keyfile" 2>/dev/null || stat -f %Lp "$keyfile")   # GNU, then BSD
[ "$mode" = 600 ] || { echo "$keyfile must be mode 0600 (is $mode): chmod 600 it" >&2; exit 1; }
pub=$(head -n1 "$pubfile")
pub_re='^ssh-ed25519 [A-Za-z0-9+/=]+( [^"\\]*)?$'
[[ $pub =~ $pub_re ]] || { echo "$pubfile isn't one ssh-ed25519 public key" >&2; exit 1; }
authkey=$(head -n1 "$keyfile" | tr -d '[:space:]')
[[ $authkey =~ ^tskey-auth-[A-Za-z0-9-]+$ ]] \
    || { echo "$keyfile doesn't hold a Tailscale auth key (tskey-auth-…)" >&2; exit 1; }

out=${4:-$here/out/user-data.yaml}      # a 4th argument: check.sh renders into a temp dir
install -d -m 0700 "$(dirname "$out")"
umask 077
# The values were checked above to hold no character awk or YAML would treat specially.
awk -v host="$host" -v pub="$pub" -v key="$authkey" '{
    gsub(/@@HOSTNAME@@/, host); gsub(/@@OPS_SSH_PUBLIC_KEY@@/, "\"" pub "\"");
    gsub(/@@TAILSCALE_AUTHKEY@@/, key); print
}' "$here/cloud-init.yaml" > "$out"
if grep -qE '@@[A-Z_]+@@' "$out"; then echo "a placeholder was left in $out" >&2; rm -f "$out"; exit 1; fi
echo "wrote $out (mode 0600). Delete it once the server exists."
