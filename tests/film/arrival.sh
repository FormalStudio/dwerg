#!/bin/sh
# The headless display samples the unlock at 240 Hz. Every fourth frame at speed, all of them at quarter speed.
set -eu
cd /src/artifacts/film
encode() {
    output=$1
    shift
    ffmpeg -y -loglevel error -filter_complex_threads 2 "$@" -frames:v 300 -r 60 -c:v libx264 -threads 4 \
        -preset fast -crf 14 -pix_fmt yuv420p -colorspace bt709 -color_trc bt709 -color_primaries bt709 \
        -movflags +faststart "$output.mp4"
}
for name in "$@"; do
    color='scale=out_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=yuv420p'
    sixty='settb=1/60,setpts=N'
    encode "unlock-$name" -i "typing-$name.mkv" -i "accepted-$name.mkv" -filter_complex \
        "[0:v]$sixty[type];[1:v]select='not(mod(n,4))',$sixty[open];[type][open]concat=n=2:v=1:a=0,tpad=start=45:stop=90:start_mode=clone:stop_mode=clone,$sixty,$color"
    encode "unlock-$name-slow" -i "accepted-$name.mkv" -vf "$sixty,$color"
    encode "lock-$name" -i "leaving-$name.mkv" -vf "tpad=start=78:stop=150:start_mode=clone:stop_mode=clone,$sixty,$color"
done
