#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# Borg with this server's backup settings, for an operator's look:
#
#   sudo -u yapp-backup /opt/yapp/current/deployment/hetzner/box/borg.sh list
#
# The key is append-only on the Storage Box, so from here `prune` and `delete` can't
# remove anything for good (storagebox-authorized-keys.sh). Pruning is the founder's,
# from their Mac (prune-backups.sh).
set -euo pipefail
# shellcheck source=borg-env.sh
. "$(dirname "$0")/borg-env.sh"
exec borg "$@"
