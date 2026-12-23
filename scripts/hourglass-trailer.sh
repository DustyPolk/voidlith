#!/usr/bin/env bash
# Makes Hourglass's trailer from the Autopilot's run.
#
#   scripts/hourglass-trailer.sh <out>          the run, then the MP4 and the GIFs
#   scripts/hourglass-trailer.sh --check <out>  only checks what is in <out>
#
# The run (`--frames`) writes every frame as a 320 by 180 PNG, the sound it played and a
# looping GIF of each set piece. ffmpeg scales the frames six times with nearest-neighbour
# pixels to a 1920 by 1080, 60 fps H.264 MP4, with the sound. Out:
#   <out>/hourglass_trailer.mp4, <out>/hourglass_<piece>.gif (five), <out>/frames/
# The script ends by checking them, and fails if one is missing or wrong.
set -euo pipefail

check_only=0
if [ "${1:-}" = "--check" ]; then
    check_only=1
    shift
fi
out=${1:?usage: scripts/hourglass-trailer.sh [--check] <out directory>}
frames="$out/frames"
mp4="$out/hourglass_trailer.mp4"
pieces=(clifftop shaft caverns forge dawn)

if [ "$check_only" = 0 ]; then
    rm -rf "$frames"
    mkdir -p "$frames"
    cargo run --release --example hourglass -- --frames "$frames"
    sound=()
    if [ -f "$frames/hourglass.wav" ]; then
        sound=(-i "$frames/hourglass.wav" -c:a aac -b:a 192k -shortest)
    fi
    ffmpeg -y -loglevel error -framerate 60 -i "$frames/frame_%05d.png" "${sound[@]}" \
        -vf "scale=1920:1080:flags=neighbor" -c:v libx264 -preset slow -tune animation -crf 18 -pix_fmt yuv420p -r 60 \
        -movflags +faststart "$mp4"
    for piece in "${pieces[@]}"; do
        mv -f "$frames/hourglass_$piece.gif" "$out/"
    done
fi

# The checks: the MP4 is 1920 by 1080 at 60 fps and about four minutes long, with sound when
# the run wrote it; each piece has its GIF.
fail() {
    echo "hourglass-trailer: $*" >&2
    exit 1
}
[ -f "$mp4" ] || fail "no $mp4"
video=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height,r_frame_rate -of csv=p=0 "$mp4")
[ "$video" = "1920,1080,60/1" ] || fail "$mp4 is $video, not 1920,1080,60/1"
seconds=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$mp4")
awk -v s="$seconds" 'BEGIN { exit !(s >= 210 && s <= 270) }' || fail "$mp4 lasts $seconds s, not about four minutes"
if [ -f "$frames/hourglass.wav" ]; then
    audio=$(ffprobe -v error -select_streams a:0 -show_entries stream=codec_type -of csv=p=0 "$mp4")
    [ "$audio" = "audio" ] || fail "$mp4 has no sound"
fi
for piece in "${pieces[@]}"; do
    gif="$out/hourglass_$piece.gif"
    [ -f "$gif" ] || fail "no $gif"
    size=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$gif")
    [ "$size" = "640,360" ] || fail "$gif is $size, not 640,360"
done
echo "hourglass-trailer: $mp4 ($video, ${seconds%.*} s) and ${#pieces[@]} GIFs in $out"
