#!/bin/sh
# Xcode pre-build phase: builds oxide-bench-runtime for the platform being built
# and copies the static library into BUILT_PRODUCTS_DIR for the Oxide targets.
set -eu

REPO_ROOT="$(cd "${PROJECT_DIR}/../.." && pwd)"
case "${PLATFORM_NAME}" in
   iphoneos) RUST_TARGET=aarch64-apple-ios; DEPLOYMENT="IPHONEOS_DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET}" ;;
   iphonesimulator) RUST_TARGET=aarch64-apple-ios-sim; DEPLOYMENT="IPHONEOS_DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET}" ;;
   macosx) RUST_TARGET=aarch64-apple-darwin; DEPLOYMENT="MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET}" ;;
   *) echo "unsupported platform ${PLATFORM_NAME}" >&2; exit 64 ;;
esac

# Keep Xcode's SDK environment out of Cargo so terminal and Xcode builds share
# fingerprints, and keep this target directory apart from the workspace one.
TARGET_DIR="${REPO_ROOT}/target/apple-bench"
env -u SDKROOT -u SDK_DIR -u SDK_NAME -u IPHONEOS_DEPLOYMENT_TARGET -u MACOSX_DEPLOYMENT_TARGET -u ARCHS -u LD -u CC -u CXX \
   "${DEPLOYMENT}" CARGO_TARGET_DIR="${TARGET_DIR}" \
   cargo build --locked --release --manifest-path "${REPO_ROOT}/Cargo.toml" -p oxide-bench-runtime --target "${RUST_TARGET}"
mkdir -p "${BUILT_PRODUCTS_DIR}"
cp "${TARGET_DIR}/${RUST_TARGET}/release/liboxide_bench_runtime.a" "${BUILT_PRODUCTS_DIR}/liboxide_bench_runtime.a"
