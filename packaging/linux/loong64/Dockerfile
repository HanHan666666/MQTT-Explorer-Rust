FROM ghcr.io/rust-lang/rust-ci@sha256:8d012140e383e22ec28edb4f62a12405ae385de29530c2af8f4e4de47b0f4937 AS rust-toolchain
FROM debian:forky-slim@sha256:d337dc50fa1d5493005d8356c64244e64ec221f72204033e93a62845f2358b05
COPY --from=rust-toolchain /x-tools/loongarch64-unknown-linux-gnu /x-tools/loongarch64-unknown-linux-gnu
ENV PATH=/x-tools/loongarch64-unknown-linux-gnu/bin:$PATH
