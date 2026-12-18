#!/usr/bin/env bash
# Reproducible Docker-host demonstration for `mork image build`:
# verifies CLI-only cache reuse, source-only invariance, lockfile invalidation,
# mutable base-tag immutability, remote-target refusal and shared RO / private RW mounts.
set -euo pipefail

MORK_BIN="${MORK_BIN:-mork}"
BASE_IMAGE="${BASE_IMAGE:-node:24-bookworm-slim}"

docker_local() {
    if [ -n "${DOCKER_HOST:-}" ]; then
        docker "$@"
    else
        docker --context default "$@"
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

tmp="$(mktemp -d)"
mutable_base="mork-demo-base:mutable-$$"
vol_rev_a="mork-demo-rev-a-$$"
vol_builder="mork-demo-builder-$$"
vol_rev_b="mork-demo-rev-b-$$"

cleanup() {
    docker_local volume rm -f "$vol_rev_a" "$vol_builder" "$vol_rev_b" >/dev/null 2>&1 || true
    docker_local image rm -f "$mutable_base" >/dev/null 2>&1 || true
    rm -rf "$tmp"
}
trap cleanup EXIT

mkdir -p "$tmp/checkout/scripts" "$tmp/checkout/src" "$tmp/checkout/node_modules" "$tmp/clis"

write_manifests() {
    local version="$1"
    cat > "$tmp/checkout/package.json" <<EOF
{
  "name": "mork-image-demo",
  "version": "$version",
  "private": true,
  "scripts": {
    "postinstall": "node scripts/install-marker.cjs"
  }
}
EOF
    cat > "$tmp/checkout/package-lock.json" <<EOF
{
  "name": "mork-image-demo",
  "version": "$version",
  "lockfileVersion": 3,
  "requires": true,
  "packages": {
    "": {
      "name": "mork-image-demo",
      "version": "$version"
    }
  }
}
EOF
}

cat > "$tmp/checkout/scripts/install-marker.cjs" <<'EOF'
const fs = require("node:fs");
const crypto = require("node:crypto");
const lock = JSON.parse(fs.readFileSync("package-lock.json", "utf8"));
fs.mkdirSync("node_modules/.demo-dep", { recursive: true });
const marker = { version: lock.version, runId: crypto.randomUUID() };
fs.writeFileSync("node_modules/.demo-dep/marker.json", JSON.stringify(marker) + "\n");
fs.writeFileSync(
  "node_modules/.demo-dep/index.js",
  `module.exports = { version: ${JSON.stringify(lock.version)} };\n`
);
EOF

cat > "$tmp/checkout/src/app.js" <<'EOF'
const dep = require("../node_modules/.demo-dep");
console.log("app-v1:" + dep.version);
EOF

write_manifests "1.0.0"

for cli in claude codex agy; do
    cat > "$tmp/clis/$cli" <<EOF
#!/bin/sh
echo "${cli}-standin 1.0"
EOF
    chmod 0755 "$tmp/clis/$cli"
done

# Use a local mutable tag pointing at BASE_IMAGE so we can also prove immutable output when a base tag moves.
docker_local image tag "$BASE_IMAGE" "$mutable_base"

cat > "$tmp/recipe.toml" <<EOF
project = "demo"
base_image = "$mutable_base"
source_dir = "checkout"
inputs = ["package.json", "package-lock.json", "scripts/install-marker.cjs"]
deps_command = "npm ci --offline --no-audit --no-fund && chown -R 1000:1000 node_modules"
deps_dir = "node_modules"

[clis.claude]
binary = "clis/claude"

[clis.codex]
binary = "clis/codex"

[clis.agy]
binary = "clis/agy"
EOF

read_marker() {
    local image="$1"
    docker_local run --rm "$image" \
        node -e 'const m = require("/work/demo/node_modules/.demo-dep/marker.json"); console.log(m.version + " " + m.runId);'
}

assert_eq() {
    local got="$1" want="$2" msg="$3"
    if [ "$got" != "$want" ]; then
        echo "FAIL: $msg (got='$got', want='$want')" >&2
        exit 1
    fi
}

assert_ne() {
    local a="$1" b="$2" msg="$3"
    if [ "$a" = "$b" ]; then
        echo "FAIL: $msg (both='$a')" >&2
        exit 1
    fi
}

echo "==> 0. Verify remote Docker/Buildx environment variables are refused"
if DOCKER_HOST=tcp://127.0.0.1:2375 "$MORK_BIN" image build "$tmp/recipe.toml" >/dev/null 2>&1; then
    echo "FAIL: remote DOCKER_HOST should have been refused" >&2
    exit 1
fi
if DOCKER_CONTEXT=remote-demo "$MORK_BIN" image build "$tmp/recipe.toml" >/dev/null 2>&1; then
    echo "FAIL: non-default DOCKER_CONTEXT should have been refused" >&2
    exit 1
fi
if BUILDX_BUILDER=remote-demo "$MORK_BIN" image build "$tmp/recipe.toml" >/dev/null 2>&1; then
    echo "FAIL: non-default BUILDX_BUILDER should have been refused" >&2
    exit 1
fi

echo "==> 1. Initial build"
img1="$(BUILDKIT_PROGRESS=plain "$MORK_BIN" image build "$tmp/recipe.toml")"
[[ "$img1" =~ ^sha256:[0-9a-f]{64}$ ]] || { echo "FAIL: invalid image ID '$img1'" >&2; exit 1; }
tag1="mork-agent-demo:${img1:7:16}"
assert_eq "$(docker_local image inspect "$tag1" --format '{{.Id}}')" "$img1" "tag1 must point to img1"
read -r ver1 run1 < <(read_marker "$img1")
assert_eq "$ver1" "1.0.0" "initial installed version"
assert_eq "$(docker_local run --rm --user 1000:1000 -e HOME=/home/node "$img1" agy)" "agy-standin 1.0" "agy v1 runs as UID 1000"

echo "==> 2. CLI-only change reuses npm ci layer and keeps img1/tag1 intact"
cat > "$tmp/clis/agy" <<'EOF'
#!/bin/sh
echo "agy-standin 2.0"
EOF
chmod 0755 "$tmp/clis/agy"
img2="$(BUILDKIT_PROGRESS=plain "$MORK_BIN" image build "$tmp/recipe.toml")"
assert_ne "$img2" "$img1" "CLI-only change must produce a new image ID"
assert_eq "$(docker_local image inspect "$tag1" --format '{{.Id}}')" "$img1" "tag1 must remain unchanged"
read -r ver2 run2 < <(read_marker "$img2")
assert_eq "$run2" "$run1" "CLI-only change must reuse cached npm ci layer"
assert_eq "$ver2" "1.0.0" "CLI-only change keeps dependency version"
assert_eq "$(docker_local run --rm --user 1000:1000 -e HOME=/home/node "$img2" agy)" "agy-standin 2.0" "updated agy runs as UID 1000"
assert_eq "$(docker_local run --rm --user 1000:1000 -e HOME=/home/node "$img2" claude)" "claude-standin 1.0" "claude unchanged"
assert_eq "$(docker_local run --rm --user 1000:1000 -e HOME=/home/node "$img2" codex)" "codex-standin 1.0" "codex unchanged"

echo "==> 3. Source-only edit does not invalidate dependencies or change image ID"
cat > "$tmp/checkout/src/app.js" <<'EOF'
const dep = require("../node_modules/.demo-dep");
console.log("app-v2:" + dep.version);
EOF
img3="$(BUILDKIT_PROGRESS=plain "$MORK_BIN" image build "$tmp/recipe.toml")"
assert_eq "$img3" "$img2" "source-only edit must reuse the exact image"
read -r ver3 run3 < <(read_marker "$img3")
assert_eq "$run3" "$run1" "source-only edit must reuse cached npm ci layer"
assert_eq "$ver3" "1.0.0" "source-only edit keeps dependency version"

echo "==> 4. Lockfile change reruns npm ci"
write_manifests "1.0.1"
img4="$(BUILDKIT_PROGRESS=plain "$MORK_BIN" image build "$tmp/recipe.toml")"
assert_ne "$img4" "$img2" "lockfile change must produce a new image ID"
tag4="mork-agent-demo:${img4:7:16}"
assert_eq "$(docker_local image inspect "$tag4" --format '{{.Id}}')" "$img4" "tag4 must point to img4"
read -r ver4 run4 < <(read_marker "$img4")
assert_ne "$run4" "$run1" "lockfile change must rerun npm ci"
assert_eq "$ver4" "1.0.1" "lockfile change installs new version"

echo "==> 5. Moving a mutable base tag produces a new immutable image ID and keeps earlier tags"
docker_local buildx build --builder default --load -t "$mutable_base" - <<EOF
FROM $BASE_IMAGE
LABEL mork.demo.mutable=v2
EOF
img5="$(BUILDKIT_PROGRESS=plain "$MORK_BIN" image build "$tmp/recipe.toml")"
assert_ne "$img5" "$img4" "moved mutable base tag must produce a new image ID"
tag5="mork-agent-demo:${img5:7:16}"
assert_eq "$(docker_local image inspect "$tag4" --format '{{.Id}}')" "$img4" "tag4 must stay immutable when base moves"
assert_eq "$(docker_local image inspect "$tag5" --format '{{.Id}}')" "$img5" "tag5 must point to img5"

echo "==> 6. Shared RO reviewer volume, private RW builder copy, and fresh volume per image"
chmod -R a+rX "$tmp/checkout"
docker_local volume create "$vol_rev_a" >/dev/null

for reviewer in reviewer-1 reviewer-2; do
    out="$(docker_local run --rm --user 1000:1000 -e HOME=/home/node \
        --mount "type=bind,src=$tmp/checkout,dst=/work/demo,readonly" \
        --mount "type=volume,src=$vol_rev_a,dst=/work/demo/node_modules,readonly" \
        "$img2" sh -c '
            set -e
            node /work/demo/src/app.js
            claude >/dev/null && codex >/dev/null && agy >/dev/null
            if touch /work/demo/ro-probe 2>/dev/null; then echo "WROTE_CHECKOUT"; exit 1; fi
            if touch /work/demo/node_modules/ro-probe 2>/dev/null; then echo "WROTE_DEPS"; exit 1; fi
        ')"
    assert_eq "$out" "app-v2:1.0.0" "$reviewer must read checkout and shared RO dependency volume without writing"
done

cp -a "$tmp/checkout" "$tmp/builder-checkout"
chmod -R a+rwX "$tmp/builder-checkout"
docker_local volume create "$vol_builder" >/dev/null

builder_out="$(docker_local run --rm --user 1000:1000 -e HOME=/home/node \
    --mount "type=bind,src=$tmp/builder-checkout,dst=/work/demo" \
    --mount "type=volume,src=$vol_builder,dst=/work/demo/node_modules" \
    "$img2" sh -c '
        set -e
        node /work/demo/src/app.js
        touch /work/demo/builder-ok
        touch /work/demo/node_modules/builder-probe
    ')"
assert_eq "$builder_out" "app-v2:1.0.0" "builder reads checkout and private RW dependency volume"
[ ! -e "$tmp/checkout/builder-ok" ] || { echo "FAIL: builder wrote into original fixture checkout" >&2; exit 1; }

docker_local run --rm --user 1000:1000 -e HOME=/home/node \
    --mount "type=bind,src=$tmp/checkout,dst=/work/demo,readonly" \
    --mount "type=volume,src=$vol_rev_a,dst=/work/demo/node_modules,readonly" \
    "$img2" sh -c 'test ! -e /work/demo/node_modules/builder-probe'

# Fresh named volume for the lockfile-updated image (never reuse vol_rev_a).
docker_local volume create "$vol_rev_b" >/dev/null
out_new="$(docker_local run --rm --user 1000:1000 -e HOME=/home/node \
    --mount "type=bind,src=$tmp/checkout,dst=/work/demo,readonly" \
    --mount "type=volume,src=$vol_rev_b,dst=/work/demo/node_modules,readonly" \
    "$img4" node /work/demo/src/app.js)"
assert_eq "$out_new" "app-v2:1.0.1" "fresh volume for img4 must expose updated dependencies"

echo "PASS: all Docker agent image build, cache, immutability, guard and mount checks succeeded"
