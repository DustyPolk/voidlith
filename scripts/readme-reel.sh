#!/usr/bin/env bash
# Cuts the README's reel of Hourglass from the frames scripts/hourglass-trailer.sh made.
#
#   scripts/readme-reel.sh <out>     reads <out>/frames, writes docs/media/hourglass.{mp4,webp}
#
# Each cut is a first and a last second of the run. The MP4 has the sound; the WebP is the
# silent loop the README shows, since GitHub plays no video file from a repository in a page.
set -euo pipefail
out=${1:?usage: scripts/readme-reel.sh <out directory of hourglass-trailer.sh>}
media="$(git rev-parse --show-toplevel)/docs/media"
mkdir -p "$media"
cuts=("21 25" "74.4 78.4" "115.6 119.1" "170.6 173" "177.5 181" "217 221" "237.2 240.5")
video="" sound="" joined="" n=0
for cut in "${cuts[@]}"; do
    read -r from to <<<"$cut"
    video+="[0:v]trim=$from:$to,setpts=PTS-STARTPTS[v$n];"
    sound+="[1:a]atrim=$from:$to,asetpts=PTS-STARTPTS,afade=t=in:d=0.05,areverse,afade=t=in:d=0.05,areverse[a$n];"
    joined+="[v$n][a$n]"
    n=$((n + 1))
done
ffmpeg -y -loglevel error -framerate 60 -i "$out/frames/frame_%05d.png" -i "$out/frames/hourglass.wav" \
    -filter_complex "$video$sound${joined}concat=n=$n:v=1:a=1[v][a];[v]split[m][w];[m]scale=1280:720:flags=neighbor[mp4];[w]fps=30,scale=640:360:flags=neighbor[webp]" \
    -map "[mp4]" -map "[a]" -c:v libx264 -preset slow -tune animation -crf 23 -pix_fmt yuv420p -c:a aac -b:a 128k -movflags +faststart "$media/hourglass.mp4" \
    -map "[webp]" -c:v libwebp_anim -lossless 1 -compression_level 4 -loop 0 "$media/hourglass.webp"
ls -l "$media"
