# Sourced by docker-image-demo.sh with DEMO_VIBE=1: `[clis.vibe]` recipes on real Docker, installed from PyPI without an account.
VIBE_VERSION="${VIBE_VERSION:-3.2.9}"
VIBE_BASE="${VIBE_BASE:-node:24-trixie-slim}"

echo "==> V1. A recipe with Vibe alone, run by a user that isn't root"
mkdir -p "$tmp/vibe-checkout/scripts"
cp "$tmp/checkout/package.json" "$tmp/checkout/package-lock.json" "$tmp/vibe-checkout/"
cp "$tmp/checkout/scripts/install-marker.cjs" "$tmp/vibe-checkout/scripts/"
# The install would fail if it read the project's own settings.
printf '[[index]]\nurl = "http://127.0.0.1:9/simple"\ndefault = true\n' > "$tmp/vibe-checkout/uv.toml"

vibe_recipe() {
    local version="$1" extra="${2:-}"
    cat > "$tmp/vibe.toml" <<RECIPE
project = "demo"
base_image = "$VIBE_BASE"
project_dockerfile = """
RUN apt-get update && apt-get install -y --no-install-recommends python3 python3-venv && rm -rf /var/lib/apt/lists/*
RUN python3 -m venv /opt/uv && /opt/uv/bin/pip install --no-cache-dir uv && ln -s /opt/uv/bin/uv /usr/local/bin/uv
RUN install -d -o node /work/demo
$extra
USER node
"""
source_dir = "vibe-checkout"
inputs = ["package.json", "package-lock.json", "scripts/install-marker.cjs", "uv.toml"]
deps_command = "npm ci --offline --no-audit --no-fund"
deps_dir = "node_modules"

[clis.vibe]
version = "$version"
RECIPE
}
vibe_build() { BUILDKIT_PROGRESS=plain "$MORK_BIN" image build "$tmp/vibe.toml"; }
vibe_version() {
    docker_local run --rm "$1" /opt/mork-vibe/bin/python -c 'from importlib.metadata import version; print(version("mistral-vibe"))'
}
# An install makes this file anew, and copying it keeps its time.
vibe_installed() { docker_local run --rm "$1" stat -c %Y /opt/mork-vibe/pyvenv.cfg; }

vibe_recipe "$VIBE_VERSION"
vimg1="$(vibe_build)"
assert_eq "$(vibe_version "$vimg1")" "$VIBE_VERSION" "the image has the recipe's version"
assert_eq "$(docker_local run --rm "$vimg1" id -un)" "node" "the image keeps the recipe's user"
docker_local run --rm "$vimg1" sh -ec '
    test "$(command -v vibe-app-server)" = /usr/local/bin/vibe-app-server
    test ! -e "$HOME/.vibe"
    test ! -w /opt/mork-vibe
    vibe-app-server --disable-external-monitoring < /dev/null'
read -r _ vrun1 < <(read_marker "$vimg1")
vtime1="$(vibe_installed "$vimg1")"

echo "==> V2. Another Vibe version reuses the npm ci layer"
other="$(docker_local run --rm "$vimg1" /opt/mork-vibe/bin/python -c '
import certifi, json, re, ssl, sys, urllib.request
def key(v): return tuple(map(int, v.split(".")))
trust = ssl.create_default_context(cafile=certifi.where())
found = json.load(urllib.request.urlopen("https://pypi.org/pypi/mistral-vibe/json", context=trust))["releases"]
older = [v for v, files in found.items()
         if re.fullmatch(r"\d+\.\d+\.\d+", v) and key(v) < key(sys.argv[1]) and any(not f["yanked"] for f in files)]
print(max(older, key=key))' "$VIBE_VERSION")"
vibe_recipe "$other"
vimg2="$(vibe_build)"
assert_eq "$(vibe_version "$vimg2")" "$other" "the image has the other version"
read -r _ vrun2 < <(read_marker "$vimg2")
assert_eq "$vrun2" "$vrun1" "a Vibe version change must reuse the npm ci layer"

echo "==> V3. A lockfile change and another CLI don't install Vibe again"
vibe_recipe "$VIBE_VERSION"
sed 's/"1\.0\.0"/"1.0.7"/' "$tmp/checkout/package-lock.json" | sed 's/"1\.0\.1"/"1.0.7"/' > "$tmp/vibe-checkout/package-lock.json"
vimg3="$(vibe_build)"
read -r vver3 vrun3 < <(read_marker "$vimg3")
assert_eq "$vver3" "1.0.7" "the changed lockfile is installed"
assert_ne "$vrun3" "$vrun1" "a lockfile change must rerun npm ci"
assert_eq "$(vibe_installed "$vimg3")" "$vtime1" "a lockfile change must not install Vibe again"
printf '\n[clis.agy]\nbinary = "clis/agy"\n' >> "$tmp/vibe.toml"
vimg4="$(vibe_build)"
assert_eq "$(docker_local run --rm "$vimg4" agy)" "agy-standin 2.0" "the other CLI is beside Vibe"
assert_eq "$(vibe_installed "$vimg4")" "$vtime1" "another CLI must not install Vibe again"
read -r _ vrun4 < <(read_marker "$vimg4")
assert_eq "$vrun4" "$vrun3" "another CLI must reuse the npm ci layer"

echo "==> V4. A Vibe that the image's user can't run, or that PyPI doesn't have, fails the build"
vibe_recipe "$VIBE_VERSION" 'RUN chmod 0700 /usr/lib/python3.*'
if vibe_build > /dev/null 2> "$tmp/vibe-fails"; then
    echo "FAIL: a Vibe its user can't run was accepted" >&2
    exit 1
fi
grep -q 'vibe-app-server --disable-external-monitoring.*did not complete successfully' "$tmp/vibe-fails" \
    || { cat "$tmp/vibe-fails" >&2; echo "FAIL: the build failed before Vibe's start" >&2; exit 1; }
vibe_recipe "999.0.0"
if vibe_build > /dev/null 2> "$tmp/vibe-fails"; then
    echo "FAIL: a version that doesn't exist was accepted" >&2
    exit 1
fi
grep -q 'mistral-vibe==999.0.0' "$tmp/vibe-fails" || { echo "FAIL: the failure doesn't name the version" >&2; exit 1; }
