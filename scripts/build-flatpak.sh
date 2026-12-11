#!/usr/bin/env bash
# Build scyrox.flatpak (single-file bundle) from the Rust sources.
#
# Prerequisites (CachyOS/Arch):
#   sudo pacman -S flatpak flatpak-builder rust   # or rustup, see README
#   flatpak install flathub org.freedesktop.Sdk//25.08 org.freedesktop.Sdk.Extension.rust-stable//25.08
#   sudo cp 99-scyrox.rules /etc/udev/rules.d/
#   sudo udevadm control --reload-rules && sudo udevadm trigger   # then replug dongle
set -euo pipefail
cd "$(dirname "$0")/.."

export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null || { echo "cargo not found (install rust/rustup)"; exit 1; }
command -v flatpak-builder >/dev/null || { echo "flatpak-builder not found"; exit 1; }

# Vendored crates for the offline Flatpak build (git-ignored; regenerable).
if [ ! -d vendor ] || [ -n "${UPDATE_VENDOR:-}" ]; then
  echo "==> cargo vendor vendor"
  cargo vendor vendor >/dev/null
fi

rm -rf target build-dir flatpak-repo
echo "==> flatpak-builder (repo flatpak-repo) build-dir com.scyrox.driver.yml"
flatpak-builder --user --force-clean --install-deps-from=flathub --repo=flatpak-repo \
  build-dir com.scyrox.driver.yml

echo "==> flatpak build-bundle scyrox.flatpak"
flatpak build-bundle flatpak-repo scyrox.flatpak com.scyrox.driver

echo "Built: scyrox.flatpak"
echo "Install (user):  flatpak install --user -y ./scyrox.flatpak"
echo "Run:             flatpak run com.scyrox.driver"
