#!/usr/bin/env bash
# lockfile.yml, job `resolve`: produce Cargo.lock and mise.lock for this commit, and
# apply rustfmt to the Rust sources (the changed files go to rustfmt-out/).
# Runs with a read-only token. Nothing is compiled: cargo only resolves versions.
set -euo pipefail

# The Rust version comes from mise.toml (single source of truth).
rust_version="$(sed -n 's/^rust[[:space:]]*=.*version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' mise.toml | head -n 1)"
if [ -z "$rust_version" ]; then
  echo "::error title=Lockfiles::Could not read the rust version from mise.toml."
  exit 1
fi

echo "mise: $(mise --version)"
echo "mise binary sha256: $(sha256sum "$(command -v mise)" | cut -d' ' -f1)"

# The committed mise.lock, if any, is put back when it cannot be refreshed below.
# Saved first: with a lockfile present, the `mise install` of the next section may
# already update it.
tmp_dir="${RUNNER_TEMP:-/tmp}"
had_lock=false
if [ -f mise.lock ]; then
  had_lock=true
  cp mise.lock "$tmp_dir/mise.lock.before"
fi

# annotate_log <level> <title> <file>
# Shows the end of a command's output as an annotation of the run. The job log needs
# a GitHub login; annotations are also served by the public API
# (repos/<owner>/<repo>/check-runs/<job id>/annotations), which is how a failure
# here is read from the maintainer's PC.
annotate_log() {
  local level="$1" title="$2" file="$3" esc body
  esc="$(printf '\033')"
  body="$(tail -n 25 "$file" \
    | tr -d '\r' \
    | sed -e "s/${esc}\\[[0-9;?]*[A-Za-z]//g" -e 's/%/%25/g' \
    | cut -c1-400 \
    | awk 'BEGIN { ORS = "%0A" } NF { print }')"
  echo "::${level} title=${title}::${body:-(no output)}"
}

# --- Cargo.lock -------------------------------------------------------------
# mise installs the toolchain through rustup; cargo is then run through rustup's
# proxy with the version pinned explicitly, so this step does not depend on how
# the mise environment is exported.
mise install rust
export RUSTUP_TOOLCHAIN="$rust_version"
cargo --version

if [ -f Cargo.lock ]; then
  # Keep every existing pin; only add or drop what the manifests changed.
  cargo update --workspace
else
  cargo generate-lockfile
fi
echo "Cargo.lock packages: $(grep -c '^\[\[package\]\]' Cargo.lock)"

# --- mise.lock --------------------------------------------------------------
# Versions of the tools in mise.toml and, for the tools mise downloads itself
# (aqua backend: cargo-deny, zizmor), the download URL and checksum for every
# platform in `lockfile_platforms`. `rust` (rustup) and `cargo:` tools have no
# download URL to lock: their entry is the exact version.
#
# `mise lock` creates the file. `mise lock --check` then fails when a locked install
# (`mise install --locked`, what jdx/mise-action runs once mise.lock exists) would
# reject it on any of those platforms: a tool without an entry, a platform without
# a URL or checksum, or a tool with no build for a platform that its `os` option
# in mise.toml does not exclude. Only a lockfile that passes the check is kept.
#
# A failure here must not block Cargo.lock: the previous mise.lock (or none) is
# kept, the reason is shown as an annotation, and CI installs from the exact
# versions in mise.toml.
export NO_COLOR=1
lock_ok=true
failed_step=""
if ! mise lock 2>&1 | tee "$tmp_dir/mise-lock.log"; then
  lock_ok=false
  failed_step="lock"
  annotate_log warning "mise lock failed" "$tmp_dir/mise-lock.log"
elif [ ! -s mise.lock ]; then
  lock_ok=false
  failed_step="lock"
  annotate_log warning "mise lock wrote no mise.lock" "$tmp_dir/mise-lock.log"
elif ! mise lock --check 2>&1 | tee "$tmp_dir/mise-lock-check.log"; then
  lock_ok=false
  failed_step="check"
  annotate_log warning "mise lock --check failed" "$tmp_dir/mise-lock-check.log"
fi

# On failure, the same command runs once more with debug output, into the job log
# only, so that a single run is enough to find the cause. Its result is ignored:
# whatever it writes is replaced by the previous mise.lock (or removed) below.
if [ "$failed_step" = "lock" ]; then
  echo "::group::mise lock (debug rerun)"
  MISE_DEBUG=1 mise lock 2>&1 || true
  echo "::endgroup::"
elif [ "$failed_step" = "check" ]; then
  echo "::group::mise lock --check (debug rerun)"
  MISE_DEBUG=1 mise lock --check 2>&1 || true
  echo "::endgroup::"
fi

if [ "$lock_ok" = true ]; then
  echo "mise.lock entries:"
  grep -E '^\[\[?tools\.' mise.lock || true
  tools="$(grep -c '^\[\[tools\.' mise.lock || true)"
  platforms="$(grep -c '^\[tools\..*platforms\.' mise.lock || true)"
  checksums="$(grep -c '^checksum = "' mise.lock || true)"
  echo "::notice title=mise.lock::Complete: ${tools} tools, ${platforms} platform entries, ${checksums} checksums."
elif [ "$had_lock" = true ]; then
  # A stale lockfile is worse than none: jdx/mise-action installs with --locked
  # whenever mise.lock exists, so a tool changed in mise.toml but missing from the
  # lockfile fails every Rust core job. Reported as an error; the exit code stays 0
  # so that Cargo.lock is still uploaded and committed.
  cp "$tmp_dir/mise.lock.before" mise.lock
  echo "::error title=mise.lock::mise.lock could not be regenerated; the stale committed mise.lock is kept. If mise.toml changed a tool, Rust core will fail at the locked install until this is fixed. The reason is in the annotation next to this one and in the job log."
else
  rm -f mise.lock
  echo "::warning title=mise.lock::mise.lock could not be generated or is incomplete; none is committed and CI installs from the exact versions in mise.toml. The reason is in the annotation next to this one and in the job log."
fi

# --- rustfmt ----------------------------------------------------------------
# rustfmt cannot run on the maintainer's PC. `cargo fmt --all` rewrites the sources
# here; every tracked .rs file under crates/ or spikes/ that it modified is copied
# to rustfmt-out/ (paths preserved) and travels in the same artifact as the lockfiles.
# No new files: only files git already tracks can be listed by `git diff`.
# A failure here (for example a syntax error that rustfmt cannot parse) must not
# block the lockfiles: it is reported as a warning and nothing is formatted.
rm -rf rustfmt-out
fmt_count=0
if cargo fmt --all 2>&1 | tee "$tmp_dir/cargo-fmt.log"; then
  while IFS= read -r -d '' f; do
    case "$f" in
      *..*) continue ;;
    esac
    if ! printf '%s\n' "$f" | grep -Eq '^(crates|spikes)/[A-Za-z0-9_./-]+\.rs$'; then
      continue
    fi
    if [ ! -f "$f" ] || [ -L "$f" ]; then
      continue
    fi
    mkdir -p "rustfmt-out/$(dirname "$f")"
    cp "$f" "rustfmt-out/$f"
    fmt_count=$((fmt_count + 1))
  done < <(git diff --name-only -z -- '*.rs')
  echo "::notice title=rustfmt::cargo fmt changed ${fmt_count} file(s)."
else
  annotate_log warning "cargo fmt failed" "$tmp_dir/cargo-fmt.log"
fi
