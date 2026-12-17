# shellcheck shell=bash
# Where box/deploy.sh keeps the pre-deploy backup and box/rollback.sh finds it: a
# directory only root writes, which the YAPP server's process can't see
# (yapp-server.service: InaccessiblePaths). Root runs both scripts, so it must never
# write, delete or read through a link someone else planted (threat model T50).
predeploy=${YAPP_PREDEPLOY:-/var/lib/yapp-predeploy}

# The directory and each parent: a real directory, root's, writable by root alone.
predeploy_dir_is_roots() {
    local p=$predeploy uid mode
    while :; do
        [ -d "$p" ] && [ ! -L "$p" ] \
            || { echo "$p isn't a real directory: not touching it" >&2; exit 1; }
        # GNU stat, then BSD's for the offline tests, which may also name their own uid.
        uid=$(stat -c %u "$p" 2>/dev/null || stat -f %u "$p")
        mode=$(stat -c %a "$p" 2>/dev/null || stat -f %Lp "$p")
        case " ${YAPP_PREDEPLOY_OWNERS:-0} " in
            *" $uid "*) ;;
            *) echo "$p isn't root's: not touching it" >&2; exit 1 ;;
        esac
        [ $(( 0$mode & 022 )) = 0 ] || [ -k "$p" ] \
            || { echo "$p is writable by others: not touching it" >&2; exit 1; }
        [ "$p" = / ] && break
        p=$(dirname "$p")
    done
}

# Nothing but plain files and directories under $1.
predeploy_has_no_links() {
    local odd
    odd=$(find "$1" ! -type f ! -type d -print -quit)
    [ -z "$odd" ] || { echo "$odd isn't a plain file: refusing this backup" >&2; exit 1; }
}
