#!/usr/bin/env bash
# Reproduce the film from an isolated Capy handoff and a runnable boundary test.
set -euo pipefail
cd "$(dirname "$0")/../.."
export LC_ALL=C
mkdir -p target/capy-film assets
work="$PWD/target/capy-film"
export CLANG_MODULE_CACHE_PATH="$PWD/target/module-cache"
cargo run --locked --quiet --example film_evidence > "$work/reply.json"
node scripts/demo/check.mjs "$work"
swiftc -O scripts/demo/Film.swift -o "$work/film"
"$work/film" "$work/evidence.json" assets/logo.png | ffmpeg -hide_banner -loglevel error -y \
  -f rawvideo -pixel_format bgra -video_size 1920x1080 -framerate 30 -i - \
  -f f32le -ar 48000 -ac 1 -i "$work/score.raw" \
  -c:v libx264 -crf 16 -threads 4 -preset veryfast -pix_fmt yuv420p -colorspace bt709 \
  -vf 'scale=out_color_matrix=bt709' -c:a aac -b:a 160k -movflags +faststart assets/Capy-Demo.mp4
ffprobe -v error -show_entries stream=codec_name,width,height,nb_frames,duration assets/Capy-Demo.mp4
