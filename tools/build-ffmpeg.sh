#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Builds the ffmpeg and ffprobe that ship inside ZipFlight's installers, from pinned sources,
# and puts them where the Tauri bundler picks them up:
#
#   app/src-tauri/binaries/zipflight-ffmpeg-<target triple>
#   app/src-tauri/binaries/zipflight-ffprobe-<target triple>
#   app/src-tauri/binaries/FFMPEG-BUILD.txt     what was built from what, for the notices
#
# It is a GPL build (x264 is GPL), which suits an AGPL app. The exact sources are named by
# commit below; that, with this script, is the "corresponding source" the GPL asks for.
#
# What is in it: every decoder, demuxer and filter ffmpeg has of its own (people bring videos
# from any camera), and only the encoders and file formats ZipFlight writes. Nothing that
# needs a library from the system besides the C library, so it runs on any Linux at least as
# new as the one it was built on: build on the oldest system you mean to support.
# That also leaves out zlib, and with it PNG and the few video formats that need it.
# No encoders of graphics cards: "Encode on the graphics card" then falls back to the
# processor. Set ZF_FFMPEG / ZF_FFPROBE to use another ffmpeg.
# The names start with "zipflight-" because a .deb installs them into /usr/bin, where plain
# "ffmpeg" would collide with the system's own.
#
# On Windows it runs in an MSYS2 MinGW shell (packages: git, make, nasm, pkgconf and the
# mingw-w64 gcc) with rustc on the PATH, and makes .exe files that need no DLL of MinGW.
#
# Needs: git, a C compiler, make, nasm, pkg-config. Takes 10 to 30 minutes.
#   tools/build-ffmpeg.sh [work directory, default target/ffmpeg-build]
set -euo pipefail

FFMPEG_REPO=https://github.com/FFmpeg/FFmpeg
FFMPEG_TAG=n7.1.6
FFMPEG_COMMIT=bfc1195a2bc9b3d88cd4d1fddfb23193a6ef08ee
X264_REPO=https://github.com/mirror/x264
X264_COMMIT=31e19f92f00c7003fa115047ce50978bc98c3a0d   # branch "stable"

root=$(cd "$(dirname "$0")/.." && pwd)
work=${1:-$root/target/ffmpeg-build}
out=$root/app/src-tauri/binaries
triple=${ZF_TARGET:-$(rustc -vV | sed -n 's/^host: //p' | tr -d '\r')}
case "$(uname -s)" in
  MINGW* | MSYS*) exe=.exe; static=-static ;;
  *) exe=; static= ;;
esac
jobs=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
mkdir -p "$work" "$out"
prefix=$work/prefix

# One commit of a repository, without its history; checked against the commit named above.
fetch() { # directory, repository, commit
  if [ "$(git -C "$1" rev-parse HEAD 2>/dev/null || true)" != "$3" ]; then
    rm -rf "$1" && mkdir -p "$1"
    git -C "$1" init -q
    git -C "$1" fetch -q --depth 1 "$2" "$3"
    git -C "$1" checkout -q FETCH_HEAD
  fi
  [ "$(git -C "$1" rev-parse HEAD)" = "$3" ] || { echo "$1 is not at $3" >&2; exit 1; }
}

fetch "$work/x264" "$X264_REPO" "$X264_COMMIT"
fetch "$work/ffmpeg" "$FFMPEG_REPO" "$FFMPEG_COMMIT"
# Without this the programs call themselves by the commit, and the version cannot be read.
echo "${FFMPEG_TAG#n}-zipflight" > "$work/ffmpeg/VERSION"

if [ ! -f "$prefix/lib/libx264.a" ]; then
  (cd "$work/x264" &&
    ./configure --prefix="$prefix" --enable-static --enable-pic --disable-cli --disable-opencl \
      --bit-depth=8 &&
    make -j"$jobs" && make install)
fi

configure=(
  --prefix="$prefix"
  --enable-gpl --enable-version3 --enable-libx264
  --enable-static --disable-shared --disable-debug --disable-doc --disable-ffplay
  --disable-autodetect --disable-network --disable-devices
  --disable-encoders
  --enable-encoder=libx264,aac,mjpeg,rawvideo,pcm_s16le
  --disable-muxers
  --enable-muxer=mp4,mov,matroska,h264,null,rawvideo,image2,image2pipe,mjpeg,wav,pcm_s16le,ffmetadata
  --disable-protocols --enable-protocol=file,pipe,fd
  --enable-indev=lavfi
  --pkg-config-flags=--static
  --extra-cflags="-I$prefix/include"
  --extra-ldflags="-L$prefix/lib $static"
)
(cd "$work/ffmpeg" &&
  PKG_CONFIG_PATH="$prefix/lib/pkgconfig" ./configure "${configure[@]}" &&
  make -j"$jobs")

strip -o "$out/zipflight-ffmpeg-$triple$exe" "$work/ffmpeg/ffmpeg$exe"
strip -o "$out/zipflight-ffprobe-$triple$exe" "$work/ffmpeg/ffprobe$exe"
chmod 755 "$out/zipflight-ffmpeg-$triple$exe" "$out/zipflight-ffprobe-$triple$exe"

cat > "$out/FFMPEG-BUILD.txt" <<NOTE
The ffmpeg and ffprobe programs that come with ZipFlight were built by tools/build-ffmpeg.sh
of ZipFlight's source from:

  FFmpeg  $FFMPEG_TAG  commit $FFMPEG_COMMIT  $FFMPEG_REPO
  x264    stable       commit $X264_COMMIT  $X264_REPO

FFmpeg is licensed under the GNU General Public License version 3 or later in this
configuration, x264 under the GNU General Public License version 2 or later. The source of
both, at exactly these commits, is at the addresses above; the script is the build recipe.

Configured with:
  ${configure[*]}

Built for $triple on $(date -u +%Y-%m-%d).
NOTE
"$out/zipflight-ffmpeg-$triple$exe" -hide_banner -version | head -1
ls -l "$out"
