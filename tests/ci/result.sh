#!/usr/bin/env bash
# Last job of the workflows that test one area: the one result that the rules of main require.
#
#   RUN=<output of changed.sh> RESULTS="<result of each job it waits for>" bash tests/ci/result.sh
#
# The first result must be the one of the job `gate`, so the workflow writes the list out. Everything must have succeeded. Only when `gate`
# said there is nothing to test (RUN=false) may the other jobs be skipped.
set -euo pipefail

read -r -a results <<< "${RESULTS:-}"
bad=0
[ "${#results[@]}" -ge 2 ] || { echo "::error title=Result::No job results were handed over."; bad=1; }
[ "${results[0]:-}" = success ] || bad=1
for result in "${results[@]:1}"; do
  case "${RUN:-}:$result" in
    true:success | false:skipped) ;;
    *) bad=1 ;;
  esac
done
echo "run=${RUN:-} results=${RESULTS:-}"
[ "$bad" -eq 0 ] || { echo "::error title=Result::Not every job of this workflow succeeded."; exit 1; }
