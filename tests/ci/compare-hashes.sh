#!/usr/bin/env bash
# rust-core.yml, job `page-hash`: the embedded page must be identical on every OS.
# A difference means a checkout changed the bytes of index.html (line endings):
# .gitattributes must keep `index.html text eol=lf`.
set -euo pipefail

names=(linux windows)
values=("${HASH_LINUX:-}" "${HASH_WINDOWS:-}")

bad=0
for i in "${!names[@]}"; do
  echo "${names[$i]}: ${values[$i]:-<missing>}"
  if ! printf '%s' "${values[$i]}" | grep -Eq '^[0-9a-f]{64}$'; then
    echo "::error title=Page hash::No page hash was reported by the ${names[$i]} job."
    bad=1
  elif [ "${values[$i]}" != "${values[0]}" ]; then
    echo "::error title=Page hash::The page embedded on ${names[$i]} differs from the one on ${names[0]}."
    bad=1
  fi
done
exit "$bad"
