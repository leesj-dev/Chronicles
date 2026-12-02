#!/bin/bash
# Builds Chronicles.app (the engine with its `desktop` feature) and packages it in a .dmg.
# The app is signed ad hoc, so it runs on this Mac; see engine/README.md for distribution.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ENGINE="$ROOT/engine"
OUT="$ROOT/dist"
# Keep the CLI on the same minor version as the tauri crate in Cargo.lock.
TAURI_CLI="@tauri-apps/cli@2.12.6"

TOOLCHAIN="$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$ENGINE/rust-toolchain.toml")"
# The Tauri CLI runs `cargo`; use the pinned toolchain's.
PATH="$(dirname "$(rustup which --toolchain "$TOOLCHAIN" cargo)"):$PATH"
export PATH
# A separate target directory keeps `cargo build --release` (the CLI) untouched.
export CARGO_TARGET_DIR="$ENGINE/target/desktop"

# One app for Apple silicon and Intel Macs; Tauri builds both and joins them with lipo.
TARGET=universal-apple-darwin
rustup target add --toolchain "$TOOLCHAIN" aarch64-apple-darwin x86_64-apple-darwin >/dev/null

cd "$ENGINE"
npx --yes "$TAURI_CLI" build --target "$TARGET" --features desktop --bundles app --ci -- --locked

APP="$CARGO_TARGET_DIR/$TARGET/release/bundle/macos/Chronicles.app"
# Ship the licenses of the bundled Rust crates inside the app.
ABOUT="$(command -v cargo-about || echo "${CARGO_HOME:-$HOME/.cargo}/bin/cargo-about")"
if [ ! -x "$ABOUT" ]; then
  echo "cargo-about is missing: cargo install --locked --features cli cargo-about" >&2
  exit 1
fi
"$ABOUT" generate --features desktop -c about.toml about.hbs \
  -o "$APP/Contents/Resources/ThirdPartyNotices.txt"
# Cargo's strip step needs rust-objcopy, which some rustup installs lack; strip here instead.
strip -x "$APP/Contents/MacOS/chronicles"
codesign --force --deep --sign - "$APP"
codesign --verify --strict "$APP"

VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ENGINE/Cargo.toml" | head -1)"
DMG="$OUT/Chronicles-$VERSION-universal.dmg"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
ditto "$APP" "$STAGE/Chronicles.app"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$OUT"
rm -f "$DMG"
hdiutil create -volname Chronicles -srcfolder "$STAGE" -fs HFS+ -format UDZO -quiet "$DMG"
echo "$DMG"

# The updater archive must contain the exact final signed app, including notices.
KEY_PATH="${TAURI_SIGNING_PRIVATE_KEY_PATH:-$HOME/.config/chronicles/updater.key}"
if [ ! -f "$KEY_PATH" ] && [ -z "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]; then
  echo "No updater key found; built DMG only (see engine/README.md for release signing)."
  exit 0
fi
if [ ! -f "$KEY_PATH" ] || [ ! -f "$KEY_PATH.pub" ]; then
  echo "Updater signing key and public key not found at $KEY_PATH" >&2
  exit 1
fi
python3 - "$ENGINE/tauri.conf.json" "$KEY_PATH.pub" <<'PYCHECK'
import json, pathlib, sys
config = json.loads(pathlib.Path(sys.argv[1]).read_text())
if config['plugins']['updater']['pubkey'] != pathlib.Path(sys.argv[2]).read_text().strip():
    sys.exit('Updater signing key does not match the public key in the app')
PYCHECK
ARCHIVE="$OUT/Chronicles-$VERSION-universal.app.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$ARCHIVE" -C "$(dirname "$APP")" "$(basename "$APP")"
npx --yes "$TAURI_CLI" signer sign --private-key-path "$KEY_PATH" --app-version "$VERSION" "$ARCHIVE"
python3 - "$VERSION" "$ARCHIVE" "$OUT/latest.json" <<'PYMANIFEST'
import json, pathlib, sys
version, archive, output = sys.argv[1:]
archive = pathlib.Path(archive)
signature = pathlib.Path(str(archive) + '.sig').read_text().strip()
url = f'https://github.com/leesj-dev/Chronicles/releases/download/v{version}/{archive.name}'
manifest = {'version': version, 'platforms': {'macos-universal': {'signature': signature, 'url': url}}}
pathlib.Path(output).write_text(json.dumps(manifest, indent=2) + '\n')
PYMANIFEST
echo "$ARCHIVE"
echo "$ARCHIVE.sig"
echo "$OUT/latest.json"
