# Shared by backup.sh, restore.sh and restore-test.sh: run Postgres tools without the
# password ever appearing in process arguments (visible to other local users via ps).
#
#   pg_use_url "$DATABASE_URL"   # exports PGPASSWORD, sets PG_URL to the URL without it
#   pg pg_dump --dbname="$PG_URL" ...
#
# With YAPP_PG_CONTAINER set, the tools run in that Docker container; `docker exec -e
# PGPASSWORD` passes the variable's value from our environment, not on the command line.

pg_use_url() {
    local url=$1 scheme rest userinfo host user pass
    scheme=${url%%://*}
    rest=${url#*://}
    if [[ $rest == *@* ]]; then
        userinfo=${rest%%@*}
        host=${rest#*@}
        user=${userinfo%%:*}
        if [[ $userinfo == *:* ]]; then
            pass=${userinfo#*:}
            # URLs percent-encode the password; libpq wants it plain.
            PGPASSWORD=$(printf '%b' "${pass//%/\\x}")
            export PGPASSWORD
        fi
        PG_URL="$scheme://$user@$host"
    else
        PG_URL=$url
    fi
}

pg() {
    if [ -n "${YAPP_PG_CONTAINER:-}" ]; then
        docker exec -i -e PGPASSWORD "$YAPP_PG_CONTAINER" "$@"
    else
        "$@"
    fi
}
