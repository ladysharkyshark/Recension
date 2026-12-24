#!/usr/bin/env bash
# Tries `recension sync` with real music, without any chance of changing it.
#
# Usage: try-lossy-copy.sh RECENSION MUSIC WORK
#
# MUSIC is only readable for the program, and so is everything else except WORK,
# which has to be a new folder. The settings, index, trash and copy all go there.
# Needs bubblewrap and ffmpeg. Prints a report without the names of any songs,
# except that failures are in WORK/*.log.
set -euo pipefail

[ $# = 3 ] || { sed -n '4p' "$0"; exit 2; }
program=$(realpath "$1") music=$(realpath "$2") work=$(realpath -m "$3")
for tool in bwrap ffmpeg ffprobe; do
    command -v $tool >/dev/null || { echo "$tool is missing"; exit 2; }
done
[ ! -e "$work" ] || { echo "$work exists already"; exit 2; }
case "$work/" in "$music"/*) echo "$work is inside the music"; exit 2 ;; esac

size=$(du -s -B1 "$music" | cut -f1)
free=$(df -B1 --output=avail "$(dirname "$work")" | tail -1)
[ "$free" -gt $((size * 2 + 5000000000)) ] || { echo "not enough free space"; exit 2; }

mkdir -p "$work"/{home/.config/recension,library/real,copy}
list() { find "$music" -printf '%P\t%y\t%s\t%T@\t%C@\n' | sort; }
list >"$work/before"

# Some music of our own, so there's always something to encode.
while read -r name rate format channels; do
    ffmpeg -nostdin -v error -f lavfi -i "anoisesrc=d=200:a=0.2:r=$rate" -ac "$channels" \
        -sample_fmt "$format" -metadata TITLE="$name" -metadata ARTIST=Noise \
        -metadata ALBUM=Generated "$work/library/$name.flac"
done <<'SONGS'
cd 44100 s16 2
cd-mono 44100 s16 1
dvd 48000 s16 2
double 88200 s32 2
high 96000 s32 2
higher 176400 s32 2
highest 192000 s32 2
surround 48000 s16 6
SONGS
cat >"$work/home/.config/recension/config.toml" <<SETTINGS
library = '$work/library'
lossy-copy = '$work/copy'
SETTINGS

recension() {
    bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --bind "$work" "$work" \
        --ro-bind "$music" "$work/library/real" --unshare-net --unshare-pid \
        --die-with-parent --clearenv --setenv HOME "$work/home" "${prefix[@]}" \
        "$program" "$@" </dev/null
}
prefix=()
# Make sure of it before Recension runs at all.
if (program=$(command -v touch); recension "$work/library/real/.recension-test") 2>/dev/null; then
    echo "the music isn't read-only"
    exit 1
fi

echo "disk: $(stat -f -c %T "$work"), music: $(numfmt --to=iec "$size")"
echo "files by type:"
find "$music" -type f | sed 's/.*\///; s/.*\.//; s/.*/\L&/' | sort | uniq -c | sort -rn | head -12

failed=0
timed() {
    local name=$1 start end
    shift
    start=$(date +%s.%N)
    recension "$@" >"$work/$name.log" 2>&1 || { failed=1; echo "$name: failed"; }
    end=$(date +%s.%N)
    printf '%s: %.1f s, %s\n' "$name" "$(awk "BEGIN { print $end - $start }")" "$(tail -1 "$work/$name.log")"
}
timed plan sync --dry-run
[ -z "$(ls "$work/copy")" ] || { echo "a dry run changed something"; exit 1; }

# As if the power went out.
prefix=(timeout -s KILL 5)
recension sync --yes >"$work/killed.log" 2>&1 || true
prefix=()
sleep 2 # It may take a moment to be gone.
echo "killed after 5 s with $(find "$work/copy" -type f | wc -l) files in the copy"
timed sync sync --yes
timed again sync --yes

echo "copy: $(du -sh "$work/copy" | cut -f1), by type:"
find "$work/copy" -type f | sed 's/.*\.//' | sort | uniq -c | sort -rn
echo "in the trash: $(find "$work/home/.local/share/Trash/files" -type f 2>/dev/null | wc -l)"

# Copies have to be identical, and songs as long as the original.
# Covers and other images aren't copied.
copied=0 encoded=0
while IFS= read -r -d '' file; do
    original=$music/${file#"$work/copy/real/"}
    if [ -f "$original" ]; then
        cmp -s "$file" "$original" || { failed=1; echo "a copy differs"; }
        copied=$((copied + 1))
    fi
done < <(find "$work/copy/real" -type f -print0 2>/dev/null)
length() { ffprobe -v error -show_entries format=duration -of csv=p=0 "$1"; }
while IFS= read -r -d '' file; do
    path=${file#"$work/copy/"}
    path=${path%.opus}
    source=
    for extension in flac wav m4a aiff aif; do
        original=$work/library/$path.$extension
        case $path in real/*) original=$music/${path#real/}.$extension ;; esac
        [ ! -f "$original" ] || source=$original
    done
    [ -n "$source" ] || continue
    ffmpeg -nostdin -v error -i "$file" -map 0:a -f null - 2>>"$work/decode.log" || failed=1
    lengths="$(length "$file") $(length "$source")"
    awk '{ d = $1 - $2; exit !(NF == 2 && d < 0.05 && d > -0.05) }' <<<"$lengths" ||
        { failed=1; echo "different lengths: $lengths"; }
    encoded=$((encoded + 1))
done < <(find "$work/copy" -name '*.opus' -print0)
echo "checked $copied copies and $encoded encoded songs"
[ ! -s "$work/decode.log" ] || { failed=1; echo "ffmpeg complained, see decode.log"; }

list >"$work/after"
if cmp -s "$work/before" "$work/after"; then
    echo "the music is unchanged ($(wc -l <"$work/before") files and folders)"
else
    failed=1
    echo "THE MUSIC CHANGED, compare before and after"
fi
exit $failed
