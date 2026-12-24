#!/usr/bin/env bash
# Stops a push that would publish something private. The words to look for
# are themselves private, so they are kept outside the repository, one per
# line, in ~/.config/mwt-tools/private-patterns.
# Enable it once: ln -s ../../scripts/check-private.sh .git/hooks/pre-push
set -euo pipefail
patterns="$HOME/.config/mwt-tools/private-patterns"
[ -s "$patterns" ] || { echo "check-private: $patterns yok, denetlenemedi." >&2; exit 1; }

# Everything that no remote has yet: contents, file names and messages.
new=$(git log --branches --not --remotes --format=%H)
[ -n "$new" ] || exit 0
bad=0
while read -r commit; do
  if git show --format='%an %ae %cn %ce%n%B' --unified=0 "$commit" | grep -v '^-' | grep -qiFf "$patterns"; then
    echo "check-private: $(git log -1 --format='%h %s' "$commit") kişisel bilgi içeriyor." >&2
    bad=1
  fi
  if git show --format= --name-only "$commit" | grep -iE '\.(jks|keystore|pem|key|apk)$|keystore\.properties|(^|/)peers\.json$'; then
    echo "check-private: yukarıdaki dosyalar gönderilemez." >&2
    bad=1
  fi
done <<< "$new"
exit "$bad"
