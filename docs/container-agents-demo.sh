#!/usr/bin/env bash
# Reproducible demonstration of `[projects.<name>.container]` on a disposable host with rootless Docker:
# a real Mork in a scratch folder runs two seats in containers with stand-in CLIs. See docs/container-agents.md.
set -euo pipefail

MORK_BIN="${MORK_BIN:-mork}"
BASE_IMAGE="${BASE_IMAGE:-node:24-bookworm-slim}"
# The commit that run.py's repository gives the other build: the same in every run.
OTHER_COMMIT=15b1fb4358c61595c31e55878cd4f280716bf450
here="$(cd "$(dirname "$0")" && pwd)"

. "$here/docker-local-guard.sh"
unset DOCKER_CONTEXT

missing() {
    echo "error: $1" >&2
    echo "  $2" >&2
    exit 1
}

for tool in docker git python3 bwrap systemctl "$MORK_BIN"; do
    command -v "$tool" >/dev/null 2>&1 || missing "$tool not found" "install it, or set MORK_BIN=/path/to/mork for Mork"
done
MORK_BIN="$(command -v "$MORK_BIN")"
if [ -z "${DOCKER_HOST:-}" ]; then
    [ -n "${XDG_RUNTIME_DIR:-}" ] || missing "XDG_RUNTIME_DIR is unset" "log in as the user that runs rootless Docker"
    DOCKER_HOST="unix://$XDG_RUNTIME_DIR/docker.sock"
fi
made_for="$("${OTHER_MORK_BIN:-false}" version --json 2>/dev/null \
    | python3 -Ic 'import json, sys; print(json.load(sys.stdin)["commit"])' 2>/dev/null)" || made_for=none
[ "$made_for" = "$OTHER_COMMIT" ] || missing "OTHER_MORK_BIN must name a second build, made for $OTHER_COMMIT" \
    "MORK_BUILD_COMMIT=$OTHER_COMMIT cargo build --release -p mork-app, then copy it away from the first build"
OTHER_MORK_BIN="$(command -v "$OTHER_MORK_BIN")"
export MORK_BIN OTHER_MORK_BIN DOCKER_HOST

facts="$(docker info --format '{{.ServerVersion}} {{.CgroupVersion}} {{.CgroupDriver}} {{.SecurityOptions}}' 2>&1)" \
    || missing "no Docker answers at $DOCKER_HOST: $facts" "systemctl --user start docker"
read -r version cgroup driver security <<<"$facts"
[[ "$security" == *name=rootless* ]] || missing "this Docker isn't rootless" "dockerd-rootless-setuptool.sh install"
[ "$cgroup $driver" = "2 systemd" ] \
    || missing "Docker uses cgroup $cgroup with $driver, not cgroup 2 with systemd" "see docs/container-agents.md"
high="$(systemctl --user show agents.slice --property MemoryHigh --value)"
[ "$high" = 17179869184 ] \
    || missing "agents.slice has MemoryHigh=$high, not 16G" "make its unit as docs/container-agents.md says"
bwrap --ro-bind / / --unshare-user --unshare-net true 2>/dev/null \
    || missing "bwrap can't make a user namespace" "Mork makes the card's clone in one: allow them for bwrap"
docker image inspect "$BASE_IMAGE" >/dev/null 2>&1 \
    || missing "the image $BASE_IMAGE isn't here, and this never pulls" "docker pull $BASE_IMAGE, or set BASE_IMAGE"

scratch="$(mktemp -d /tmp/mork-demo.XXXXXX)"
image="mork-container-demo:$(basename "$scratch" | tr '[:upper:].' '[:lower:]-')"
draft=""
result=1

# Only processes, containers and networks of this run's own scratch folder.
own_processes() {
    local p
    for p in /proc/[0-9]*; do
        # A process may end between the listing and the read.
        if { tr '\0' '\n' <"$p/cmdline"; } 2>/dev/null | head -n 3 | grep -qF "$scratch/"; then echo "${p#/proc/}"; fi
    done
}
own_containers() {
    local id
    for id in $(docker ps -aq --no-trunc --filter label=mork.container); do
        if docker container inspect --format '{{range .Mounts}}{{println .Source}}{{end}}' "$id" 2>/dev/null \
            | grep -qF "$scratch/"; then echo "$id"; fi
    done
}
own_networks() {
    local name
    for name in $(docker network ls --filter label=mork.container --format '{{.Name}}'); do
        # A container's folder outlives its network.
        if [ -d "$scratch/home/containers/$name" ]; then echo "$name"; fi
    done
}
cleanup() {
    set +e
    local id pids
    for id in $(own_containers); do
        if [ "$result" -ne 0 ]; then
            mkdir -p "$scratch/left/$id"
            docker logs "$id" >"$scratch/left/$id/docker.log" 2>&1
            # Not `docker cp`: rootless Docker can't copy out of a container with a read-only mount.
            docker exec "$id" sh -c 'tar -C "$HOME" -cf - .' >"$scratch/left/$id/home.tar" 2>"$scratch/left/$id/tar.log" \
                || echo "The files of container $id couldn't be saved: $(tail -n 1 "$scratch/left/$id/tar.log")" >&2
        fi
    done
    pids="$(own_processes)"
    [ -z "$pids" ] || kill -9 $pids 2>/dev/null
    for id in $(own_containers) $draft; do docker rm -f "$id" >/dev/null 2>&1; done
    for id in $(own_networks); do docker network rm "$id" >/dev/null 2>&1; done
    docker image rm -f "$image" >/dev/null 2>&1
    if [ "$result" -eq 0 ]; then
        rm -rf "$scratch"
    else
        echo "The run's logs and records stay in $scratch" >&2
    fi
}
trap cleanup EXIT

draft="$(docker create --network none "$BASE_IMAGE" true)"
for file in bin/claude bin/codex lib/steps.js; do
    docker cp "$here/container-agents-demo/${file#*/}" "$draft:/usr/local/$file" >/dev/null
done
# Settings of an image's own, which must not reach its Codex.
docker commit --change 'USER node' --change 'WORKDIR /home/node' \
    --change 'ENV OPENAI_API_KEY=image-key CODEX_HOME=/nowhere' "$draft" "$image" >/dev/null
docker rm "$draft" >/dev/null
draft=""

echo "Docker $version, rootless, $DOCKER_HOST"
echo "Kernel $(uname -r), $(. /etc/os-release && echo "$PRETTY_NAME")"
echo "Image $image from $BASE_IMAGE"
result=0
python3 -I "$here/container-agents-demo/run.py" "$scratch" "$image" "$OTHER_COMMIT" || result=$?
exit "$result"
