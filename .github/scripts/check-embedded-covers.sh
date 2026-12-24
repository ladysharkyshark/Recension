#!/usr/bin/env bash
# Counts the songs whose embedded pictures ffmpeg complains about. Only reads.
#
# Usage: check-embedded-covers.sh MUSIC
#
# Prints no names. For each complaint there's the size of the picture, how it starts
# and how it ends, which tells whether it's complete.
set -euo pipefail

check() {
    local errors kind
    errors=$(ffmpeg -nostdin -v error -i "$1" -map 0:a -t 0 -f null - 2>&1 || true)
    case $errors in
        *"No JPEG data"*) kind="no JPEG data" ;;
        *EXIF*) kind="bad EXIF" ;;
        *) return ;;
    esac
    ffmpeg -nostdin -v quiet -i "$1" -map 0:v:0 -c copy -f image2pipe - </dev/null |
        od -An -v -tx1 | tr -d ' \n' |
        awk -v kind="$kind" '{ n = length($0)
            printf "%s, %d bytes, %s...%s\n", kind, n / 2, substr($0, 1, 24), substr($0, n - 7) }' || true
}
export -f check
find "$1" -type f -iname '*.flac' -print0 | xargs -0 -n1 -P"$(nproc)" bash -c 'check "$1"' _ | sort | uniq -c
echo "checked $(find "$1" -type f -iname '*.flac' | wc -l) songs"
