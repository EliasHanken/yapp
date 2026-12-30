# shellcheck shell=bash
# The shapes of the public values an app is built with for updates (ADR-0018), in one
# place for every script: the app reads them with crates/client-core's `build_source`.
# Sourced, not run.

# The update source: an https URL with a host, ending in /, no user, query or fragment.
update_source_re='^https://[^/@?#]+/([^?#]*/)?$'
# An ed25519 public key: 32 bytes of base64.
update_key_re='^[A-Za-z0-9+/]{43}=$'
# An Apple team ID.
# shellcheck disable=SC2034 # for whoever sources this
update_team_re='^[A-Z0-9]{10}$'
