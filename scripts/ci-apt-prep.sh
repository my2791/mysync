#!/bin/sh
# The runner image lists Microsoft's package source, which nothing here
# installs from. When it answers 403, every `apt-get update` fails and the
# job with it (CI run 215). Take it out before any apt step.
set -eu
for f in /etc/apt/sources.list.d/*; do
  [ -f "$f" ] || continue
  if grep -q 'packages\.microsoft\.com' "$f"; then
    sudo rm -f "$f"
  fi
done
