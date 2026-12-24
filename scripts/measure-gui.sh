#!/usr/bin/env bash
# Measures scrolling and memory of the window, and prints a short table.
#
#   scripts/measure-gui.sh [ALBUMS...]
#
# It makes a library for each number of albums (1000 and 10000 by default) and
# scrolls through it twice: `cold` has to make small covers first, and `warm`
# finds them in the cache. The window covers the whole screen and closes itself.
# Don't touch it for 10 to 60 seconds each time, depending on the screen.
#
# All of its files are in a new temporary folder, which it removes at the end.
# It needs about 1.5 GB there for 10000 albums. Nothing else is read or changed.
set -euo pipefail

if (($# == 0)); then
    set -- 1000 10000
fi
cd "$(git rev-parse --show-toplevel)"
cargo build --quiet --release -p recension-gui --features measure
cargo build --quiet --release -p recension-cli
cargo build --quiet --release -p recension-testkit --example library
target=$(cargo metadata --format-version 1 --no-deps | grep -o '"target_directory":"[^"]*"' | cut -d '"' -f 4)
bin=$target/release

folder=$(mktemp -d -t recension-measure.XXXXXX)
trap 'rm -rf "$folder"' EXIT
export XDG_CONFIG_HOME=$folder/config XDG_DATA_HOME=$folder/data
export XDG_STATE_HOME=$folder/state XDG_CACHE_HOME=$folder/cache
mkdir -p "$XDG_CONFIG_HOME/recension"

row() {
    printf '%6s %-5s %5s | %6s %6s %6s %5s | %6s %6s %6s | %6s %6s %8s\n' "$@"
}
echo "Commit $(git rev-parse --short HEAD). Frames and work in ms, memory in MB."
row albums cache speed usual 99% most late work 99% most start peak graphics

for albums; do
    rm -rf "$folder"/{music,data,cache}
    "$bin/examples/library" "$folder/music" "$albums"
    echo "library = \"$folder/music\"" >"$XDG_CONFIG_HOME/recension/config.toml"
    "$bin/recension" scan >"$folder/log" 2>&1 || {
        tail -n 5 "$folder/log"
        exit 1
    }
    for cache in cold warm; do
        "$bin/recension-gui" >"$folder/result" 2>"$folder/log" || {
            tail -n 5 "$folder/log"
            exit 1
        }
        declare -A value=()
        while read -r name rest; do
            value[$name]=$rest
        done <"$folder/result"
        if [[ -z ${value[window]:-} ]]; then
            echo "The window closed too early"
            exit 1
        fi
        grep '^speed' "$folder/result" | while read -r _ speed usual most99 most late work work99 workmost; do
            row "$albums" "$cache" "$speed" "$usual" "$most99" "$most" "$late" \
                "$work" "$work99" "$workmost" \
                "${value[start_mb]}" "${value[peak_mb]}" "${value[graphics_mb]}"
        done
    done
done
echo "Window ${value[window]}, 599 frames for each speed (pixels per frame)."
