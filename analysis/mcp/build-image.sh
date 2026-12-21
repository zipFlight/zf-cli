#!/usr/bin/env bash
# Builds the telemetry server's container image from the `zf` program on this machine.
#
#   analysis/mcp/build-image.sh [path/to/zf]
#
# Without an argument: $ZF, then the workspace's release build (built if missing), then `zf` on
# the PATH. Environment: IMAGE (default zipflight.local/zf-mcp:local), BASE_IMAGE (default: this
# machine's distribution, from /etc/os-release).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
image="${IMAGE:-zipflight.local/zf-mcp:local}"

zf="${1:-${ZF:-}}"
if [ -z "$zf" ]; then
  target="$(cd "$root" && cargo metadata --format-version 1 --no-deps 2>/dev/null \
    | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])' 2>/dev/null || true)"
  if [ -n "$target" ]; then
    if [ ! -x "$target/release/zf" ]; then
      echo "building zf (release)…" >&2
      (cd "$root" && cargo build --release -p zf-cli)
    fi
    zf="$target/release/zf"
  else
    zf="$(command -v zf || true)"
  fi
fi
[ -n "$zf" ] && [ -x "$zf" ] || { echo "no zf program found: pass its path, or set ZF" >&2; exit 1; }

base="${BASE_IMAGE:-}"
if [ -z "$base" ]; then
  # shellcheck disable=SC1091
  . /etc/os-release
  case "${ID:-}" in
    ubuntu) base="ubuntu:${VERSION_ID}" ;;
    debian) base="debian:${VERSION_ID}-slim" ;;
    fedora) base="fedora:${VERSION_ID}" ;;
    arch|manjaro|endeavouros) base="archlinux:latest" ;;
    linuxmint|pop|zorin|elementary|neon)
      [ -n "${UBUNTU_CODENAME:-}" ] || { echo "set BASE_IMAGE to the Ubuntu release this system is based on, such as ubuntu:24.04" >&2; exit 1; }
      base="ubuntu:${UBUNTU_CODENAME}" ;;
    *) echo "unknown distribution '${ID:-}': set BASE_IMAGE to an image with this machine's glibc or newer" >&2; exit 1 ;;
  esac
fi

context="$(mktemp -d)"
probe="$(mktemp -d)"
trap 'rm -rf "$context" "$probe"' EXIT
cp "$zf" "$context/zf"
cp "$here/Dockerfile" "$context/Dockerfile"
# The server runs as you inside the container, so it can read whatever you can read: a library
# in a private folder or on a network share included.
run_as="${RUN_AS:-$(id -u):$(id -g)}"
echo "image $image from $zf ($("$zf" --version 2>/dev/null || echo '?')) on $base, running as $run_as" >&2
docker build --quiet --build-arg "BASE_IMAGE=$base" --build-arg "RUN_AS=$run_as" -t "$image" "$context" >/dev/null

# The image must answer as an MCP server, or the agents get no tools and say nothing about it.
# It is asked the way aiSlang asks, over an empty library.
mkdir "$probe/flights"
reply="$(printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"build-image","version":"0"}}}' \
  | docker run -i --rm -v "$probe:/data:ro" "$image" /data 2>&1 | head -n 1 || true)"
case "$reply" in
  *'"serverInfo"'*) echo "ok: $image answers" ;;
  *) echo "the image is built but does not answer as an MCP server. It said:" >&2; echo "  $reply" >&2
     echo "if that names a shared library (lib….so) or GLIBC, set BASE_IMAGE to a newer release of your distribution" >&2; exit 1 ;;
esac
