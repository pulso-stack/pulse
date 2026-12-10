#!/bin/bash -eu
# ClusterFuzzLite build step: compiles the cargo-fuzz targets of fuzz/ with the sanitizer
# flags set by the base image, and copies them (plus any seed corpus) to $OUT.
cd "$SRC/pulse"
# -a: debug assertions on as well; overflow checks come from fuzz/Cargo.toml.
cargo fuzz build -O -a --fuzz-dir fuzz
release_dir=fuzz/target/x86_64-unknown-linux-gnu/release
for target in $(cargo fuzz list --fuzz-dir fuzz); do
  cp "$release_dir/$target" "$OUT/"
  if [ -d "fuzz/corpus-seed/$target" ]; then
    (cd "fuzz/corpus-seed/$target" && zip -q -r "$OUT/${target}_seed_corpus.zip" .)
  fi
done
