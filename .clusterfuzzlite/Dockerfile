# ClusterFuzzLite build image (https://google.github.io/clusterfuzzlite/), pinned by digest.
# base-builder-rust:v1 ships an older nightly than the workspace's rust-version (1.100), so a
# pinned newer nightly is installed and selected through RUSTUP_TOOLCHAIN (which also
# overrides rust-toolchain.toml: cargo-fuzz needs nightly for the sanitizers).
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:503035e2840f0e084684762b6b1ba4e5bde4a9999f2246ce9d4772f670812ea2
ENV RUSTUP_TOOLCHAIN=nightly-2026-12-08
RUN rustup toolchain install nightly-2026-12-08 --profile minimal --component rust-src
COPY . $SRC/pulse
WORKDIR $SRC/pulse
COPY .clusterfuzzlite/build.sh $SRC/
