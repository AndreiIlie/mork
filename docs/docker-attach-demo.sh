#!/usr/bin/env bash
# Reproducible Docker-host demonstration for `mork container smoke` and `mork container attach`:
# verifies remote-env and inside-wall refusals, full fixture round trip with disconnect/reconnect
# gap semantics, scoped cleanup, client stdin EOF draining final live frames and real exit status.
set -euo pipefail

MORK_BIN="${MORK_BIN:-mork}"
BASE_IMAGE="${BASE_IMAGE:-node:24-bookworm-slim}"

# Refuse remote Docker environment variables before running any docker command.
if [ -n "${DOCKER_HOST:-}" ]; then
    if [[ ! "$DOCKER_HOST" =~ ^unix:///[^[:space:]]+$ ]] \
        || [[ "${DOCKER_HOST#unix:///}" == *//* ]] \
        || [[ "$DOCKER_HOST" == */ ]] \
        || [[ "$DOCKER_HOST" == */./* ]] \
        || [[ "$DOCKER_HOST" == */../* ]] \
        || [[ "$DOCKER_HOST" == */. ]] \
        || [[ "$DOCKER_HOST" == */.. ]]; then
        echo "error: refusing non-local DOCKER_HOST; only a local unix:/// socket is allowed" >&2
        exit 1
    fi
fi
if [ -n "${DOCKER_CONTEXT:-}" ] && [ "$DOCKER_CONTEXT" != "default" ]; then
    echo "error: refusing non-local DOCKER_CONTEXT ($DOCKER_CONTEXT)" >&2
    exit 1
fi
if [ -n "${DOCKER_TLS_VERIFY:-}" ] || [ -n "${DOCKER_CERT_PATH:-}" ]; then
    echo "error: refusing remote Docker TLS environment variables" >&2
    exit 1
fi

docker_local() {
    if [ -n "${DOCKER_HOST:-}" ]; then
        DOCKER_CONTEXT= docker "$@"
    else
        DOCKER_CONTEXT=default docker --context default "$@"
    fi
}

if ! command -v "$MORK_BIN" >/dev/null 2>&1; then
    echo "error: MORK_BIN ($MORK_BIN) not found; set MORK_BIN=/path/to/mork" >&2
    exit 1
fi
if ! docker_local version >/dev/null 2>&1; then
    echo "error: local Docker daemon is not reachable" >&2
    exit 1
fi
if ! docker_local image inspect "$BASE_IMAGE" >/dev/null 2>&1; then
    echo "error: preloaded local image '$BASE_IMAGE' is not present; preload it or set BASE_IMAGE" >&2
    exit 1
fi

attach_cid=""
cleanup() {
    if [ -n "$attach_cid" ]; then
        docker_local rm -f "$attach_cid" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

echo "==> 0. Verify remote Docker environment variables and inside-wall execution are refused"
if DOCKER_HOST=tcp://127.0.0.1:2375 "$MORK_BIN" container smoke --image "$BASE_IMAGE" >/dev/null 2>&1; then
    echo "FAIL: remote DOCKER_HOST should have been refused" >&2
    exit 1
fi
if DOCKER_CONTEXT=remote-demo "$MORK_BIN" container smoke --image "$BASE_IMAGE" >/dev/null 2>&1; then
    echo "FAIL: non-default DOCKER_CONTEXT should have been refused" >&2
    exit 1
fi
if DOCKER_TLS_VERIFY=1 "$MORK_BIN" container smoke --image "$BASE_IMAGE" >/dev/null 2>&1; then
    echo "FAIL: DOCKER_TLS_VERIFY should have been refused" >&2
    exit 1
fi
if MORK_JOB=demo-job "$MORK_BIN" container smoke --image "$BASE_IMAGE" >/dev/null 2>&1; then
    echo "FAIL: MORK_JOB inside-wall invocation should have been refused" >&2
    exit 1
fi
if MORK_AGENT_SOCK=/tmp/agent.sock "$MORK_BIN" container attach nonexistent >/dev/null 2>&1; then
    echo "FAIL: MORK_AGENT_SOCK inside-wall invocation should have been refused" >&2
    exit 1
fi

echo "==> 1. Run built-in fixture round trip via mork container smoke"
smoke_out="$("$MORK_BIN" container smoke --image "$BASE_IMAGE")"
echo "$smoke_out"
smoke_cid="$(printf '%s\n' "$smoke_out" | awk -F= '$1=="container_id"{print $2}')"
[ -n "$smoke_cid" ] || { echo "FAIL: smoke output missing container_id" >&2; exit 1; }
if docker_local container inspect "$smoke_cid" >/dev/null 2>&1; then
    echo "FAIL: smoke container '$smoke_cid' was not cleaned up" >&2
    exit 1
fi

echo "==> 2. Verify mork container attach --logs --json drains final live frames on stdin EOF and reports exit code"
attach_cid="$(docker_local create -i --network none "$BASE_IMAGE" /bin/sh -c '
    printf "PRIOR_OUT\n"
    printf "PRIOR_ERR\n" >&2
    while IFS= read -r line; do
        case "$line" in
            GO)
                printf "FINAL_LIVE_OUT\n"
                printf "FINAL_LIVE_ERR\n" >&2
                exit 7
                ;;
        esac
    done
')"
docker_local start "$attach_cid" >/dev/null

for _ in $(seq 1 50); do
    if docker_local logs "$attach_cid" 2>&1 | grep -q 'PRIOR_OUT'; then
        break
    fi
    sleep 0.1
done

set +e
attach_out="$(printf 'GO\n' | "$MORK_BIN" container attach "$attach_cid" --logs --json)"
attach_rc=$?
set -e
echo "$attach_out"

if [ "$attach_rc" -ne 7 ]; then
    echo "FAIL: expected container exit status 7, got $attach_rc" >&2
    exit 1
fi
printf '%s\n' "$attach_out" | grep -q '"kind":"retained"' || { echo "FAIL: missing retained event" >&2; exit 1; }
printf '%s\n' "$attach_out" | grep -q '"kind":"gap"' || { echo "FAIL: missing gap event" >&2; exit 1; }
printf '%s\n' "$attach_out" | grep -q 'FINAL_LIVE_OUT' || { echo "FAIL: missed final live stdout frame" >&2; exit 1; }
printf '%s\n' "$attach_out" | grep -q 'FINAL_LIVE_ERR' || { echo "FAIL: missed final live stderr frame" >&2; exit 1; }
printf '%s\n' "$attach_out" | grep -q '"status_code":7' || { echo "FAIL: missing JSON exit status 7" >&2; exit 1; }

echo "PASS: all Docker attach transport, gap, stdin-EOF drain, exit-status, guard and cleanup checks succeeded"
