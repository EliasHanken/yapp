# shellcheck shell=bash
# A pretend machine: a small container with a program of ours in it, made from the image the
# dev database runs on, so there's nothing to download. Source it with these set:
#
#   name   what the script is called in what it prints
#   dir    its folder

: "${name:?}" "${dir:?}"

image=postgres:18

box_runs() { [[ "$(docker container inspect -f '{{.State.Running}}' "$1" 2>/dev/null)" == true ]]; }

# Run program $2 of folder $3 in box $1, which calls itself $4; what follows is for docker.
# Nothing of this computer is in it but a copy of that folder, which it can't change; it has
# no rights, little memory, and what it writes (32 MB in /srv/$2) is gone when it stops.
run_box() {
  local box="$1" program="$2" from="$3" calls_itself="$4" own="uid=65534,gid=65534"
  shift 4
  docker rm --force "$box" >/dev/null 2>&1 || true
  if ! docker image inspect "$image" >/dev/null 2>&1; then
    echo "$name: there's no $image here: start the dev database first (docs/development.md)" >&2
    return 1
  fi
  rm -rf "${dir:?}/$box"
  mkdir -p "$dir/$box"
  cp "$from"/* "$dir/$box/"
  docker run --detach --rm --pull never --name "$box" --hostname "$calls_itself" \
    --memory 256m --memory-swap 256m --cpus 1 --pids-limit 64 \
    --read-only --cap-drop ALL --security-opt no-new-privileges --user 65534:65534 \
    --tmpfs "/srv/$program:size=32m,$own" --tmpfs "/run/$program:size=8m,$own" \
    --tmpfs "/var/lib/postgresql:size=1m" \
    --volume "$(cd "$dir/$box" && pwd -P):/opt/$program:ro" \
    "$@" --entrypoint "/opt/$program/$program" "$image" keep >/dev/null
}

# Wait until $2, said by the program in box $1 when asked $3, or say what's in its log.
box_says() {
  local box="$1" said="$2"
  shift 2
  for _ in $(seq 60); do
    [[ "$(docker exec "$box" "$@" 2>/dev/null)" != *"$said"* ]] || return 0
    sleep 0.25
  done
  docker logs "$box" >&2 || true
  echo "$name: the machine $box didn't start" >&2
  return 1
}

stop_box() {
  box_runs "$1" || return 0
  docker stop "$1" >/dev/null
  echo "$name: stopped $1"
}
