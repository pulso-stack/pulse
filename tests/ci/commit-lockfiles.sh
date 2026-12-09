#!/usr/bin/env bash
# lockfile.yml, job `commit`: copy the lockfiles and the rustfmt-formatted .rs files
# produced by the `resolve` job into the checkout, commit them as github-actions[bot] and push to the same branch.
# This is the only script that runs with a write token; it runs no cargo and no mise.
set -euo pipefail

branch="${BRANCH:?BRANCH is required}"
lock_dir="${LOCK_DIR:?LOCK_DIR is required}"

case "$branch" in
  rust/*) ;;
  *) echo "::error title=Lockfiles::Refusing to push to '$branch': only rust/** branches."; exit 1 ;;
esac

# If the branch moved while this run was working, a newer run handles the newer commit.
remote_head="$(git ls-remote origin "refs/heads/$branch" | cut -f1)"
if [ "$remote_head" != "$(git rev-parse HEAD)" ]; then
  echo "::notice title=Lockfiles::The branch moved during this run; nothing is committed."
  exit 0
fi

if [ ! -f "$lock_dir/Cargo.lock" ]; then
  echo "::error title=Lockfiles::The resolve job produced no Cargo.lock."
  exit 1
fi
cp "$lock_dir/Cargo.lock" Cargo.lock
git add -- Cargo.lock
# The resolve job uploads mise.lock only when it is complete (`mise lock --check`);
# without one, the committed mise.lock (if any) stays as it is.
if [ -f "$lock_dir/mise.lock" ]; then
  cp "$lock_dir/mise.lock" mise.lock
  git add -- mise.lock
fi

# Files formatted by `cargo fmt --all` in the resolve job (rustfmt-out/, paths kept).
# Each path is checked again here: it must match the allowlist, hold no `..`, and name
# a regular file that already exists in this checkout. Nothing else is copied.
fmt_dir="$lock_dir/rustfmt-out"
if [ -d "$fmt_dir" ]; then
  while IFS= read -r -d '' src; do
    rel="${src#"$fmt_dir"/}"
    case "$rel" in
      *..*) echo "::warning title=Lockfiles::Skipping '$rel': path contains '..'."; continue ;;
    esac
    if ! printf '%s\n' "$rel" | grep -Eq '^(crates|spikes)/[A-Za-z0-9_./-]+\.rs$'; then
      echo "::warning title=Lockfiles::Skipping '$rel': not an allowed path."
      continue
    fi
    if [ ! -f "$rel" ] || [ -L "$rel" ]; then
      echo "::warning title=Lockfiles::Skipping '$rel': not an existing file in the checkout."
      continue
    fi
    cp "$src" "$rel"
    git add -- "$rel"
  done < <(find "$fmt_dir" -type f -print0)
fi

if ! git diff --cached --quiet -- '*.rs'; then
  message="CI: update lockfiles and apply rustfmt"
elif git diff --cached --quiet -- Cargo.lock; then
  message="Update mise.lock (CI)"
elif git diff --cached --quiet -- mise.lock; then
  message="Update Cargo.lock (CI)"
else
  message="Update Cargo.lock and mise.lock (CI)"
fi

if git diff --cached --quiet; then
  echo "::notice title=Lockfiles::Lockfiles and formatting are already up to date."
  exit 0
fi

git -c user.name='github-actions[bot]' \
    -c user.email='41898282+github-actions[bot]@users.noreply.github.com' \
    commit --message "$message"
git push origin "HEAD:refs/heads/$branch"

# A push made with the workflow token starts no workflow, so start the checks here.
# The dispatch may be refused while rust-core.yml is not on the default branch yet (the
# Actions tab has no "Run workflow" button in that case either); an empty commit pushed
# by a person always works.
if gh workflow run rust-core.yml --ref "$branch"; then
  echo "::notice title=Lockfiles::Lockfiles committed; Rust core was started on the new commit."
else
  echo "::warning title=Lockfiles::Lockfiles committed, but Rust core could not be started automatically. Push an empty commit to start it: git commit --allow-empty -m 'Run CI' && git push"
fi
