# The server of Silicon Interfaces, and nothing else. deploy/pods/README.md says how to try it.
# Both stages must have the same Debian: a program built on 13 does not start on 12.
# Rust 1.101.0 has no image of its own yet, so the newest one installs it.
FROM rust:1.100.0-trixie AS build
# rust-toolchain.toml also asks for rustfmt and clippy. This skips downloading them.
ENV RUSTUP_TOOLCHAIN=1.101.0
WORKDIR /src
COPY rust-toolchain.toml ./
RUN grep -q "\"$RUSTUP_TOOLCHAIN\"" rust-toolchain.toml || { echo "Give the Dockerfile the Rust version of rust-toolchain.toml"; exit 1; }
RUN rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal

# First only the dependencies, with empty programs, so that a change in our code does not build them again.
COPY Cargo.toml Cargo.lock ./
COPY vendor vendor
COPY crates/core/Cargo.toml crates/core/
COPY crates/client/Cargo.toml crates/client/
COPY crates/server/Cargo.toml crates/server/
COPY crates/cli/Cargo.toml crates/cli/
RUN mkdir crates/core/src crates/client/src crates/server/src crates/cli/src \
 && touch crates/core/src/lib.rs crates/client/src/lib.rs \
 && echo 'fn main() {}' | tee crates/server/src/main.rs > crates/cli/src/main.rs \
 && cargo build --release --locked -p silicon-interfaces-server --bin interfaces-api

COPY migrations migrations
COPY crates crates
# Cargo compares dates, and our files can be older than the empty ones it just built.
RUN find crates -name '*.rs' -exec touch {} + \
 && cargo build --release --locked -p silicon-interfaces-server --bin interfaces-api \
 && install -D target/release/interfaces-api /out/server

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /out/server /server
EXPOSE 8080
ENTRYPOINT ["/server"]
