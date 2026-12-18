#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
target=aarch64-unknown-linux-musl
cargo build --locked --release --target "$target" -p family-server -p family-migrate
cp "${CARGO_TARGET_DIR:-target}/$target/release/family-server" "${CARGO_TARGET_DIR:-target}/$target/release/family-migrate" deploy/Dockerfile "$stage/"
docker build --platform linux/arm64 --network=none --tag family-space:0.1.0-arm64 "$stage"
docker image save --output family-space-0.1.0-arm64.tar family-space:0.1.0-arm64
