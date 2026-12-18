# Sourced by the Docker demo scripts: refuses remote Docker environment variables before any docker command.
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
