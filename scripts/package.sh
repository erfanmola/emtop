#!/usr/bin/env bash
# Packages an already built target into dist/ as .tar.gz, .deb and .rpm.
# Needs cargo-deb and cargo-generate-rpm.
set -euo pipefail

target=${1:?usage: scripts/package.sh <target-triple> <version>}
version=${2:?usage: scripts/package.sh <target-triple> <version>}
cd "$(dirname "$0")/.."

name=emtop-$version-$target
rm -rf target/package
mkdir -p "target/package/$name" dist
cp "target/$target/release/emtop" README.md LICENSE contrib/emtop.service "target/package/$name/"
tar -C target/package -czf "dist/$name.tar.gz" "$name"

# The system packages install to /usr/bin, unlike a hand-copied binary.
sed 's|%h/.local/bin/emtop|/usr/bin/emtop|' contrib/emtop.service > target/package/emtop.service
cargo deb --no-build --no-strip --target "$target" --output dist/
# rpm has its own names for two of the architectures.
case $target in
    armv7*) rpm_arch=(--arch armv7hl) ;;
    riscv64*) rpm_arch=(--arch riscv64) ;;
    *) rpm_arch=() ;;
esac
cargo generate-rpm --target "$target" "${rpm_arch[@]}" --output dist/
