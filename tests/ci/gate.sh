#!/usr/bin/env bash
# rust-core.yml, job `gate`: are the Rust jobs able to run on this commit?
# They need the workspace and a committed Cargo.lock (every cargo call uses --locked).
# The lockfile is generated in CI by lockfile.yml, so the first push of a branch has none:
# the Rust jobs are then skipped with a notice instead of failing.
set -euo pipefail

ready=true
if [ ! -f Cargo.toml ]; then
  ready=false
  echo "::notice title=Rust jobs skipped::There is no Cargo.toml on this commit yet."
elif [ ! -f Cargo.lock ]; then
  ready=false
  echo "::notice title=Rust jobs skipped::Cargo.lock is not committed yet. The Lockfiles workflow generates it and commits it to this branch; the Rust jobs run on that commit."
fi
if [ ! -f mise.lock ]; then
  echo "::notice title=mise.lock missing::Tools are installed from the exact versions in mise.toml, without locked checksums, until the Lockfiles workflow commits mise.lock."
fi

echo "ready=$ready" >> "${GITHUB_OUTPUT:-/dev/stdout}"
