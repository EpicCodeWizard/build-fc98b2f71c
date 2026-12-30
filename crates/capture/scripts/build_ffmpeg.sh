#!/bin/sh
# Builds a minimal static libavcodec/libavutil (H.264, HEVC and AAC decoders; AAC is the
# sound of a wireless phone, AAC-ELD) with MSVC into
# third_party/ffmpeg-build. Run through build_ffmpeg.cmd (sets up the MSVC env and nasm).
set -e
here="$(cd "$(dirname "$0")/.." && pwd)"
tp="$here/third_party"
# in-tree: configure then uses "." as the source path; a native (non-MSYS) make cannot
# read the /c/... paths an out-of-tree build writes into the Makefile
cd "$here/third_party/ffmpeg"
# without .d files make can't tell that a flag changed
if [ -n "$FF_RECONFIGURE" ] && [ -f ffbuild/config.mak ]; then make clean; fi
[ -f ffbuild/config.mak ] && [ -z "$FF_RECONFIGURE" ] || ./configure --toolchain=msvc --arch=x86_64 --target-os=win64 \
  --prefix=../ffmpeg-build --enable-static --disable-shared --disable-programs --disable-doc \
  --disable-everything --disable-autodetect --disable-network --disable-debug \
  --disable-avformat --disable-avdevice --disable-avfilter --disable-swresample --disable-swscale \
  --enable-decoder=h264,hevc,aac --enable-parser=h264,hevc \
  --x86asmexe=nasm --extra-cflags="-MT -O2" --pkg-config-flags=--static
# no .d files: the awk dependency pipe does not survive a native make's quoting (one-shot build)
nodep='CCDEP=: CXXDEP=: ASDEP=: HOSTCCDEP=:'
# the version string; without it version.sh would describe the git repo around the sources
rev='REVISION=n8.1.3'
make -j"${JOBS:-16}" $nodep $rev
# staged, so a failed build leaves the current libraries alone
rm -rf "$tp/ffmpeg-new-build"
make install $nodep $rev prefix=../ffmpeg-new-build
[ -f "$tp/ffmpeg-new-build/lib/avcodec.lib" ]
[ -f "$tp/ffmpeg-new-build/lib/avutil.lib" ]
[ -n "$STAGE_ONLY" ] && exit 0
rm -rf "$tp/ffmpeg-build"
mv "$tp/ffmpeg-new-build" "$tp/ffmpeg-build"
