#!/usr/bin/env bash
# Compile and test the work branch you are on (wip/<name>) on GitHub, and print what came back.
#   bash tools/ci.sh            push, wait for both systems (at most 40 minutes), print the logs
#   bash tools/ci.sh linux      wait for Linux only (window tests, clippy, all Rust tests)
#   bash tools/ci.sh windows    wait for Windows only (compile + clippy of the Windows code)
# Needs nothing but git: the check (.github/workflows/check.yml) sends its log back as a branch.
set -u
b=$(git branch --show-current); name=${b#wip/}
[ "$b" != "$name" ] || { echo "Not on a wip/ branch."; exit 2; }
[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "Commit first."; exit 2; }
sha=$(git rev-parse HEAD)
git push -q -f origin "HEAD:refs/heads/$b" || exit 2
systems=${1:-linux windows}; bad=0; end=$((SECONDS + 2400))
for s in $systems; do
  while :; do
    git fetch -q -f origin "refs/heads/ci/$name-$s:refs/remotes/origin/ci/$name-$s" 2>/dev/null
    m=$(git log -1 --format=%s "refs/remotes/origin/ci/$name-$s" 2>/dev/null)
    case "$m" in "$sha"*) break;; esac
    [ $SECONDS -lt $end ] || { echo "$s: no answer in 40 minutes"; bad=1; break; }
    sleep 20
  done
  echo "=================== $s: ${m#* }"
  case "$m" in "$sha ok") git show "origin/ci/$name-$s:log.txt" | grep -E "^#####|test result" ;;
    "$sha"*) bad=1; git show "origin/ci/$name-$s:log.txt" | tail -c 24000 ;; esac
done
exit $bad
