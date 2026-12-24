#!/bin/sh
# measure.sh BLOCKS SECONDS: takes turns between the old and the new version, never both at once.
for block in $(seq "$1"); do
  if [ $((block % 2)) = 1 ]; then order="old new"; else order="new old"; fi
  for version in $order; do ./live-$version $version "$2"; sleep 2; done
done
