#!/usr/bin/env bash
# Reproducible demonstration of `[projects.<name>.container]` on a disposable host with rootless Docker:
# a real Mork in a scratch folder runs seats in containers. With stand-in CLIs it runs a report card, with
# DEMO_BUILDER=1 a full card to its landing, with DEMO_PREVIEW=1 one with a preview, with DEMO_REVIEW=1 a branch's
# reviews, with DEMO_PR=1 pull request reviews and the upgrade exception against a simulated GitHub forge, with DEMO_HOSTED=1 full cards through their PRs on
# a simulated Bitbucket and GitHub, with DEMO_LOOKBACK=1 the look-backs or, with DEMO_SELF_BUILD=1, Mork's builds of
# itself; on a host taken offline, a report card with the real ones that REAL_CLIS names, at a stand-in provider: Claude
# and Codex or, with DEMO_AGY=1, agy alone or, with DEMO_VIBE=1, Vibe alone.
# See docs/container-agents.md.
set -euo pipefail

MORK_BIN="${MORK_BIN:-mork}"
REAL_CLIS="${REAL_CLIS:-}"
DEMO_BUILDER="${DEMO_BUILDER:-}"
DEMO_PREVIEW="${DEMO_PREVIEW:-}"
DEMO_REVIEW="${DEMO_REVIEW:-}"
DEMO_PR="${DEMO_PR:-}"
DEMO_HOSTED="${DEMO_HOSTED:-}"
DEMO_LOOKBACK="${DEMO_LOOKBACK:-}"
DEMO_SELF_BUILD="${DEMO_SELF_BUILD:-}"
DEMO_AGY="${DEMO_AGY:-}"
DEMO_VIBE="${DEMO_VIBE:-}"
BASE_IMAGE_GIVEN="${BASE_IMAGE:-}"
# Builder, preview, review, PR, hosted and self-build runs seed ignored node_modules/kept; only report, preview and PR runs reload to OTHER_MORK_BIN.
clones="$DEMO_BUILDER$DEMO_PREVIEW$DEMO_REVIEW$DEMO_PR$DEMO_HOSTED$DEMO_SELF_BUILD"
standins="$clones$DEMO_LOOKBACK"
chosen="$standins$DEMO_AGY$DEMO_VIBE"
# Vibe is a Python program with its libraries, so its image has it from the start.
[ -z "$DEMO_VIBE" ] || BASE_IMAGE="${BASE_IMAGE:-mork-demo-vibe:3.2.9}"
# Every container card now gets a clone in its container, so all runs need an image with Git.
BASE_IMAGE="${BASE_IMAGE:-node:24-trixie}"
# The commits that the scenario's repository gives the other builds: the same in every run.
OTHER_COMMIT=15b1fb4358c61595c31e55878cd4f280716bf450
INCOMPAT_COMMIT=f5b21f97ef7f4e43a080ba4deed5d9aad1af48e8
here="$(cd "$(dirname "$0")" && pwd)"

. "$here/docker-local-guard.sh"
unset DOCKER_CONTEXT

missing() {
    echo "error: $1" >&2
    echo "  $2" >&2
    exit 1
}

modes=0
for m in "$DEMO_BUILDER" "$DEMO_PREVIEW" "$DEMO_REVIEW" "$DEMO_PR" "$DEMO_HOSTED" "$DEMO_LOOKBACK" "$DEMO_SELF_BUILD" "$DEMO_AGY" "$DEMO_VIBE"; do [ -z "$m" ] || modes=$((modes + 1)); done
[ "$modes" -le 1 ] || missing "one run is made at a time" \
    "set at most one of DEMO_BUILDER, DEMO_PREVIEW, DEMO_REVIEW, DEMO_PR, DEMO_HOSTED, DEMO_LOOKBACK, DEMO_SELF_BUILD, DEMO_AGY and DEMO_VIBE"
[ -z "$REAL_CLIS" ] || [ -z "$standins" ] || missing "this run has stand-in CLIs only" "unset REAL_CLIS"
[ -z "$DEMO_AGY" ] || [ -n "$REAL_CLIS" ] || missing "this run has the real agy only" "set REAL_CLIS to a folder with it"
[ -z "$DEMO_VIBE" ] || [ -n "$REAL_CLIS" ] || missing "this run has the real Vibe only" "set REAL_CLIS to the folder of its programs"
clis=(claude codex)
providers=(api.anthropic.com platform.claude.com chatgpt.com auth.openai.com)
stand_in=provider.py
if [ -n "$DEMO_AGY" ]; then
    clis=(agy)
    providers=(oauth2.googleapis.com www.googleapis.com cloudcode-pa.googleapis.com daily-cloudcode-pa.googleapis.com
        antigravity.google)
    stand_in=google.py
fi
if [ -n "$DEMO_VIBE" ]; then
    clis=(vibe-app-server)
    providers=(api.mistral.ai auth.mistral.ai chat.mistral.ai console.mistral.ai)
    stand_in=mistral.py
fi
if [ -n "$DEMO_SELF_BUILD" ]; then
    [ -n "$BASE_IMAGE_GIVEN" ] || missing "no image to build Mork in" \
        "set BASE_IMAGE to one with Mork's toolchain, made as docs/container-agents.md says"
    # The checkout whose last commit the last scene builds.
    DEMO_SOURCE="$(realpath "${DEMO_SOURCE:-$here/..}")"
    git -C "$DEMO_SOURCE" rev-parse --verify -q HEAD >/dev/null || missing "$DEMO_SOURCE is no checkout" "set DEMO_SOURCE"
    export DEMO_SOURCE
fi
for tool in docker git tar python3 bwrap systemctl "$MORK_BIN"; do
    command -v "$tool" >/dev/null 2>&1 || missing "$tool not found" "install it, or set MORK_BIN=/path/to/mork for Mork"
done
MORK_BIN="$(command -v "$MORK_BIN")"
if [ -n "$REAL_CLIS" ]; then
    command -v openssl >/dev/null 2>&1 || missing "openssl not found" "install it: it makes this run's certificates"
    for cli in "${clis[@]}"; do
        # A link would lead Mork's walls to a folder that they don't show.
        { [ -x "$REAL_CLIS/$cli" ] && [ ! -L "$REAL_CLIS/$cli" ]; } \
            || missing "REAL_CLIS has no program $cli" "copy the Linux programs of ${clis[*]} there, not links to them"
    done
    REAL_CLIS="$(realpath "$REAL_CLIS")"
    export REAL_CLIS
fi
if [ -z "${DOCKER_HOST:-}" ]; then
    [ -n "${XDG_RUNTIME_DIR:-}" ] || missing "XDG_RUNTIME_DIR is unset" "log in as the user that runs rootless Docker"
    DOCKER_HOST="unix://$XDG_RUNTIME_DIR/docker.sock"
fi
[ -n "$DEMO_PR$DEMO_PREVIEW" ] || [ -z "$chosen" ] || OTHER_MORK_BIN="${OTHER_MORK_BIN:-$MORK_BIN}" OTHER_COMMIT=""
made_for="$("${OTHER_MORK_BIN:-false}" version --json 2>/dev/null \
    | python3 -Ic 'import json, sys; print(json.load(sys.stdin)["commit"])' 2>/dev/null)" || made_for=none
[ -z "$OTHER_COMMIT" ] || [ "$made_for" = "$OTHER_COMMIT" ] || missing "OTHER_MORK_BIN must name a second build, made for $OTHER_COMMIT" \
    "MORK_BUILD_COMMIT=$OTHER_COMMIT cargo build --release -p mork-app, then copy it away from the first build"
OTHER_MORK_BIN="$(command -v "$OTHER_MORK_BIN")"
if [ -n "$DEMO_PR" ]; then
    incompat_for="$("${INCOMPAT_MORK_BIN:-false}" version --json 2>/dev/null \
        | python3 -Ic 'import json, sys; print(json.load(sys.stdin)["commit"])' 2>/dev/null)" || incompat_for=none
    [ "$incompat_for" = "$INCOMPAT_COMMIT" ] \
        || missing "INCOMPAT_MORK_BIN must name a third build with another Mini-Mork protocol, made for $INCOMPAT_COMMIT" \
            "see docs/container-agents.md under The PR review's run"
    INCOMPAT_MORK_BIN="$(command -v "$INCOMPAT_MORK_BIN")"
    export INCOMPAT_MORK_BIN INCOMPAT_COMMIT
fi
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
    || missing "bwrap can't make a user namespace" "Mork uses bwrap for host-mode cards and reports: allow user namespaces for bwrap"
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
# The names that this run's builds of Mork gave their containers and networks.
own_builds() {
    python3 -Ic 'import glob, json, sys
for path in glob.glob(sys.argv[1] + "/*/builds/src/*/order.json"):
    print(json.load(open(path))["container"])' "$scratch"
}
# The names of the containers that made this run's candidates, by the folders that are left of them.
own_candidates() {
    python3 -Ic 'import glob, hashlib, os, sys
for path in glob.glob(sys.argv[1] + "/*/candidates/*"):
    home, job = os.path.dirname(os.path.dirname(path)), os.path.basename(path)
    print("mork-candidate-" + hashlib.sha256(f"{home}\n{job}".encode()).hexdigest()[:16])' "$scratch"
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
    for id in $(own_builds); do
        docker rm -f "$id" >/dev/null 2>&1
        docker network rm "$id" >/dev/null 2>&1
    done
    for id in $(own_candidates); do docker rm -f "$id" >/dev/null 2>&1; done
    docker image rm -f "$image" >/dev/null 2>&1
    if [ "$result" -eq 0 ]; then
        # Vibe leaves folders that even their owner can't write to.
        [ -z "$DEMO_VIBE" ] || chmod -R u+w "$scratch"
        rm -rf "$scratch"
    else
        echo "The run's logs and records stay in $scratch" >&2
    fi
}
trap cleanup EXIT

# Tries the real providers' names without the proxy, by Node or by Python; says which one answered.
reaches_node='for (const host of process.argv.slice(1)) {
  const s = require("net").connect(443, host)
  s.setTimeout(8000, () => s.destroy())
  s.on("connect", () => { console.log(host); s.destroy() })
  s.on("error", () => {})
}'
reaches_python='import socket, sys
for host in sys.argv[1:]:
    try:
        socket.create_connection((host, 443), 8).close()
        print(host)
    except OSError:
        pass'
offline() {
    local reached
    reached="$(python3 -Ic "$reaches_python" "${providers[@]}")"
    [ -z "$reached" ] || missing "this host reaches ${reached//$'\n'/, }" "take it offline: no real CLI may meet a provider"
    # A container that couldn't try has shown nothing.
    reached="$(docker run --rm "$image" node -e "$reaches_node" "${providers[@]}")" \
        || missing "a container couldn't try to reach the providers" "see Docker's words above"
    [ -z "$reached" ] || missing "a container reaches ${reached//$'\n'/, }" "take this host offline"
}

# Every container card needs /work/demo owned by its user; builder and review runs also seed an ignored dependency.
folder="mkdir -p /work/demo && chown -R node /work && command -v node"
[ -z "$clones" ] || folder="mkdir -p /work/demo/node_modules && echo kept >/work/demo/node_modules/kept && chown -R node /work && command -v node"
# Settings of an image's own that would have agy use an API key's provider.
[ -z "$DEMO_AGY" ] || folder="at=/home/node/.gemini/antigravity-cli && mkdir -p \$at && echo '{\"modelProvider\": \"gemini\"}' >\$at/settings.json && chown -R node /home/node/.gemini && $folder"
# A key of an image's own that would have Vibe leave the subscription.
[ -z "$DEMO_VIBE" ] || folder="mkdir -p /home/node/.vibe && echo MISTRAL_API_KEY=image-key >/home/node/.vibe/.env && chown -R node /home/node/.vibe && $folder"
draft="$(docker create --network none --user 0 "$BASE_IMAGE" sh -c "$folder")"
node="$(docker start -a "$draft")"
if [ -n "$DEMO_BUILDER$DEMO_PR$DEMO_HOSTED$DEMO_LOOKBACK" ]; then
    # The seats of a project without containers run their stand-in on the host.
    docker cp -L "$draft:$node" "$scratch/node" >/dev/null
    "$scratch/node" --version >/dev/null || missing "the image's Node doesn't run on this host" "install libstdc++6"
fi
# Settings of an image's own, which must not reach its CLIs.
own=(--change 'USER node' --change 'WORKDIR /home/node' --change 'ENV OPENAI_API_KEY=image-key CODEX_HOME=/nowhere')
if [ -n "$REAL_CLIS" ]; then
    python3 -I "$here/container-agents-demo/$stand_in" "$scratch/provider"
    DEMO_PROVIDER_PORT="$(python3 -Ic 'import socket; print(socket.create_server(("127.0.0.1", 0)).getsockname()[1])')"
    export DEMO_PROVIDER_PORT
    programs=("$REAL_CLIS"/*)
    [ -z "$DEMO_AGY" ] || programs=("$REAL_CLIS/agy")
    [ -z "$DEMO_VIBE" ] || programs=()
    for file in "${programs[@]}"; do
        docker cp -L "$file" "$draft:/usr/local/bin/" >/dev/null
    done
    # In place of the providers' real authorities, in the image's own bundle, which Codex reads as in a live image.
    authority=/etc/ssl/certs/ca-certificates.crt
    install -d -m 755 "$scratch/system" "$scratch/system/ssl" "$scratch/system/ssl/certs"
    install -m 644 "$scratch/provider/trust/ca.pem" "$scratch/system/${authority#/etc/}"
    docker cp "$scratch/system/." "$draft:/etc/" >/dev/null
    own+=(--change 'ENV ANTHROPIC_API_KEY=image-key ANTHROPIC_BASE_URL=http://127.0.0.1:9'
        --change "ENV HTTPS_PROXY=http://127.0.0.1:$DEMO_PROVIDER_PORT"
        --change "ENV NODE_EXTRA_CA_CERTS=$authority")
    scenario=real.py
    if [ -n "$DEMO_AGY" ]; then
        own+=(--change 'ENV GEMINI_API_KEY=image-key GOOGLE_API_KEY=image-key GOOGLE_GENAI_USE_VERTEXAI=true')
        scenario=agy.py
    fi
    if [ -n "$DEMO_VIBE" ]; then
        own+=(--change "ENV MISTRAL_API_KEY=image-key VIBE_HOME=/nowhere SSL_CERT_FILE=$authority")
        scenario=vibe.py
    fi
else
    for file in bin/claude bin/codex lib/steps.js; do
        docker cp "$here/container-agents-demo/${file#*/}" "$draft:/usr/local/$file" >/dev/null
    done
    scenario=run.py
    [ -z "$DEMO_BUILDER" ] || scenario=builder.py
    [ -z "$DEMO_PREVIEW" ] || scenario=preview.py
    [ -z "$DEMO_REVIEW" ] || scenario=review.py
    [ -z "$DEMO_PR" ] || scenario=pr.py
    [ -z "$DEMO_HOSTED" ] || scenario=hosted.py
    [ -z "$DEMO_LOOKBACK" ] || scenario=lookback.py
    [ -z "$DEMO_SELF_BUILD" ] || scenario=selfbuild.py
fi
docker commit "${own[@]}" "$draft" "$image" >/dev/null
docker rm "$draft" >/dev/null
draft=""

docker run --rm --network none "$image" git --version >/dev/null 2>&1 \
    || missing "the image $BASE_IMAGE has no git for its user" "set BASE_IMAGE to one that has"

[ -z "$DEMO_SELF_BUILD" ] || docker run --rm --network none "$image" sh -c 'cargo --version && cc --version && npm --version' >/dev/null \
    || missing "the image $BASE_IMAGE can't build Mork as its user" "make it as docs/container-agents.md says"

echo "Docker $version, rootless, $DOCKER_HOST"
echo "Kernel $(uname -r), $(. /etc/os-release && echo "$PRETTY_NAME")"
echo "Image $image from $BASE_IMAGE"
if [ -n "$REAL_CLIS" ]; then
    offline
    if [ -n "$DEMO_VIBE" ]; then
        # The program tells no version of its own.
        echo "Vibe in the image: $(docker run --rm --network none "$image" /opt/vibe/bin/pip show mistral-vibe | grep ^Version)"
        clis=()
    fi
    for cli in "${clis[@]}"; do
        echo "$cli in the image: $(docker run --rm --network none "$image" "$cli" --version)"
    done
fi
result=0
python3 -I "$here/container-agents-demo/$scenario" "$scratch" "$image" "$OTHER_COMMIT" || result=$?
exit "$result"
