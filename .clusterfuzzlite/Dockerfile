# ClusterFuzzLite build image (https://google.github.io/clusterfuzzlite/), pinned by digest.
# base-builder-rust:v1 ships an older nightly than the workspace's rust-version (1.100), so a
# pinned newer nightly is installed and selected through RUSTUP_TOOLCHAIN (which also
# overrides rust-toolchain.toml: cargo-fuzz needs nightly for the sanitizers).
FROM gcr.io/oss-fuzz-base/base-builder-rust@sha256:f17ba485c16f614eb1d19f8ca89bf8904b5ce6416f9a367617cd65e5107bf749
ENV RUSTUP_TOOLCHAIN=nightly-2026-12-08
RUN rustup toolchain install nightly-2026-12-08 --profile minimal --component rust-src
COPY . $SRC/pulse
WORKDIR $SRC/pulse
COPY .clusterfuzzlite/build.sh $SRC/
