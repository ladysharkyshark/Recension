#!/usr/bin/env bash
# Benchmarks the current checkout against another commit, on the same machine,
# and fails if anything became slower.
#
#   .github/scripts/compare-benchmarks.sh origin/master
#
# Further arguments go to Criterion, such as `--measurement-time 1`.
#
# Criterion only reports regressions. It never fails because of one, so this
# reads its results. The whole confidence interval has to be above the limit,
# so that noise alone rarely triggers it.
set -euo pipefail

base=$1
shift
limit=0.10 # 0.10 is 10% slower
benches=crates/sincope/benches/convert.rs

cd "$(git rev-parse --show-toplevel)"
if ! git cat-file -e "$base:$benches" 2>/dev/null; then
    echo "$base has no benchmarks yet, so there is nothing to compare with."
    exit 0
fi

old=$(mktemp -d)
CRITERION_HOME=$(mktemp -d)
export CRITERION_HOME
trap 'git worktree remove --force "$old"; rm -rf "$CRITERION_HOME"' EXIT
git worktree add --quiet --detach "$old" "$base"

# Each version needs its own target folder. If they share one, cargo takes the
# second for an unchanged copy of the first and benchmarks the old code twice.
bench() {
    (cd "$1" && CARGO_TARGET_DIR="$1/target" cargo bench -p sincope --bench convert -- "${@:2}")
}
bench "$old" --save-baseline base "$@"
bench "$PWD" --baseline-lenient base "$@"

slower=0
while IFS= read -r -d '' file; do
    name=$(basename "$(dirname "$(dirname "$file")")")
    read -r low change <<<"$(jq -r '.median | "\(.confidence_interval.lower_bound) \(.point_estimate)"' "$file")"
    printf '%-20s %+.1f%%\n' "$name" "$(jq -n "$change * 100")"
    if jq -en "$low > $limit" >/dev/null; then
        echo "::error::$name became slower"
        slower=1
    fi
done < <(find "$CRITERION_HOME" -path '*/change/estimates.json' -print0)
exit $slower
