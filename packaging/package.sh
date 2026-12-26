#!/bin/sh
# Builds dtpilot for this Windows or macOS computer and packs what a friend downloads, into packaging/out/.
# Run by GitHub (.github/workflows). Not signed by a known developer.
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked -p pe-cli --features ai
cargo build --release --locked -p pe-app
out=packaging/out
mkdir -p $out/dtpilot
cp LICENSE README.md $out/dtpilot/
if [ "$(uname)" = Darwin ]; then
  app=$out/dtpilot/dtpilot.app/Contents
  mkdir -p $app/MacOS
  cp target/release/dtpilot target/release/dtpilot-window $app/MacOS/
  cp packaging/macos/Info.plist $app/
  # Without at least this free signature, Macs with Apple's chips call the app damaged.
  codesign --force --deep --sign - $out/dtpilot/dtpilot.app
  codesign --verify --deep --strict $out/dtpilot/dtpilot.app
  # ditto keeps the permission to run and the signature.
  ditto -c -k --keepParent $out/dtpilot "$out/dtpilot-macos-$(uname -m).zip"
else
  cp target/release/dtpilot.exe target/release/dtpilot-window.exe $out/dtpilot/
  (cd $out && 7z a -bd dtpilot-windows-x64.zip dtpilot)
fi
rm -r $out/dtpilot
ls -l $out
