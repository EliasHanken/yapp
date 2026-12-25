# shellcheck shell=bash
# Shared by showcase.sh and lab/update.sh: calls on this machine only. Source it after
# lib/throwaway.sh, once these are set too:
#
#   media       the name of its LiveKit in Docker
#   media_port  its port; the two after it carry the sound

: "${name:?}" "${dir:?}" "${media:?}" "${media_port:?}"

stop_media() {
  if docker container inspect "$media" >/dev/null 2>&1; then
    docker stop --time 2 "$media" >/dev/null
    echo "$name: stopped $media"
  fi
}

# A LiveKit of its own, set up as for the tests but with keys made just now.
start_media() {
  # The version the tests run against (.github/workflows/ci.yml says what another needs).
  local livekit=livekit/livekit-server:v1.14.0
  local tcp=$((media_port + 1)) udp=$((media_port + 2))
  docker image inspect "$livekit" >/dev/null 2>&1 ||
    fail "there's no $livekit here: docker pull it first (docs/running.md)"
  stop_media
  docker rm --force "$media" >/dev/null 2>&1 || true
  media_key="$name-$(openssl rand -hex 4)"
  media_secret="$(openssl rand -hex 32)"
  mkdir -p "$dir/media"
  (
    umask 077
    sed -e "s/tcp_port: .*/tcp_port: $tcp/" -e "s/udp_port: .*/udp_port: $udp/" \
      crates/media-livekit/tests/livekit.yaml >"$dir/media/livekit.yaml"
    printf 'keys:\n  %s: %s\n' "$media_key" "$media_secret" >>"$dir/media/livekit.yaml"
  )
  docker run --detach --rm --pull never --name "$media" --memory 512m \
    --publish "127.0.0.1:$media_port:7880/tcp" \
    --publish "127.0.0.1:$tcp:$tcp/tcp" --publish "127.0.0.1:$udp:$udp/udp" \
    --volume "$PWD/$dir/media/livekit.yaml:/livekit.yaml:ro" \
    "$livekit" --config /livekit.yaml --node-ip 127.0.0.1 >/dev/null
  for _ in $(seq 60); do
    curl -fs "http://127.0.0.1:$media_port" >/dev/null 2>&1 && return
    sleep 0.25
  done
  fail "calls didn't start (docker logs $media)"
}

# Run "$@", a server, with what it needs to use that LiveKit. Nothing else gets the keys.
with_media() {
  YAPP_MEDIA_URL="ws://127.0.0.1:$media_port" YAPP_MEDIA_API_URL="http://127.0.0.1:$media_port" \
    YAPP_MEDIA_API_KEY="$media_key" YAPP_MEDIA_API_SECRET="$media_secret" "$@"
}
