# Chronicles Rust crate

The `chronicles` binary collects usage with tokscale-core, serves the embedded web dashboard, exports standalone HTML, and syncs another Mac over SSH. See the [project README](../README.md) for setup and data locations.

## Build and run

Requires Rust 1.100. The local `rust-toolchain.toml` selects it through rustup.

```sh
cd engine
cargo build --release --locked
./target/release/chronicles serve
```

```text
chronicles serve [--port 8768] [--demo] [--offline] [--web-dir DIR]
chronicles export PATH [--demo] [--offline]
chronicles sync [--host macmini] [--offline]
chronicles report [--offline] [--clients a,b] [--exclude a,b] [--home DIR]
chronicles --list-clients
```

`report` prints `{"engine", "tokscaleCore", "clients": [{id, name}], "messages": [...]}`. Each message has `client`, `model`, `provider`, `session`, `dedup`, `timestamp` (epoch milliseconds), token counts (`output` includes `reasoning`), `messages`, `cost` (USD or null), and `costSource` (`estimated`, `partial`, `reported`, or `unpriced`). `--clients` selects harnesses and `--exclude` removes harnesses from that selection. Cursor appears in the list of upstream clients. Local and remote scans omit its history.

The page starts a sync with `POST /api/sync`, which requires the `X-Chronicles-Sync` header so that other sites cannot trigger it. It runs SSH only when an import exists, using the host saved in it.

The in-process collector and sync import share report conversion and event ID generation. The server captures tokscale stderr during serialized scans on Unix and surfaces lines beginning with `Warning:`. The raw `report` command leaves diagnostics on stderr for the sync caller. `--offline` uses cached pricing, and reports use `TOKSCALE_CONFIG_DIR` when set. tokscale-core loads pricing once per process, so the in-process collector keeps its own price list. The first scan downloads it if a saved list is missing or over an hour old. After that, the first scan once the list is an hour old starts a download in the background, and the first scan after it finishes uses the new list, also for records already in the source cache. A source that fails keeps its saved list. `--offline` and `TOKSCALE_PRICING_CACHE_ONLY` never download, and a server in either mode must be restarted to read changed price files. On macOS the server asks the allocator to return unused memory after each usage request.

The in-process collector and `report` recover missing VS Code Copilot Chat requests from workspace and empty-window JSON snapshots and journals. Recorded usage is priced through tokscale-core. Requests saved without token counts are included as unpriced with zero tokens. Session files are read in parallel, at most four at a time, and only the fields recovery needs are parsed. `cache/copilot-requests-v1.json` in the engine directory keeps those fields, without chat text, so a later scan reads only files whose size or modification time changed. Deleting it makes the next scan read every file again.

## macOS app

```sh
scripts/build-dmg.sh
```

This builds `Chronicles.app` and writes `dist/Chronicles-<version>-universal.dmg`, one app for Apple silicon and Intel Macs, with the usual drag-to-Applications layout. It needs Node (the script runs the Tauri CLI with `npx`) and `cargo-about`, which writes the licenses of the bundled crates to `Contents/Resources/ThirdPartyNotices.txt` from `about.toml` and `about.hbs`. The script adds the `x86_64-apple-darwin` and `aarch64-apple-darwin` Rust targets if missing, and builds in `target/desktop`, so `target/release/chronicles` stays the plain CLI.

The app is this crate built with the `desktop` feature, which adds [Tauri](https://tauri.app). It shows the same dashboard in the system WebKit view. The page loads from `chronicles://localhost/` and the engine answers in the same process, so no port is opened. Opening the app runs the binary without arguments; with arguments, `Chronicles.app/Contents/MacOS/chronicles` is the full CLI, so `sync` can copy it to another Mac as usual.

Chronicles lives in the menu bar. **Show in Dock** in its menu adds the Dock icon and applies immediately; the choice is saved in `.local/app.json`. Closing the window keeps the app in the menu bar, and **Quit Chronicles** quits it. The installed app keeps its data in `~/Library/Application Support/Chronicles` (an app built inside a checkout uses the checkout, like the CLI).

The icons in `icons/` come from `design/`. `tray.png` is `design/tray.svg` at 36 px, used as a template image. `Assets.car` and `Chronicles.icns` are compiled from `design/Chronicles.icon` with Xcode 26, so building the app does not need Xcode. Recompile them from the repository root, using absolute paths, after the design changes:

```sh
xcrun actool "$PWD/design/Chronicles.icon" --compile "$PWD/engine/icons" --platform macosx \
  --minimum-deployment-target 11.0 --app-icon Chronicles --output-partial-info-plist "$TMPDIR/icon.plist"
```

The app is signed ad hoc, so it opens on the Mac that built it. Before giving it to others, sign it with a Developer ID certificate and notarize it; until then, Gatekeeper blocks a downloaded copy. The `desktop` feature currently builds on macOS only.

## tokscale-core dependency

Parsing and pricing come from `tokscale-core`, the MIT-licensed library of the [tokscale](https://github.com/junhoyeo/tokscale) project by Junho Yeo. `Cargo.toml` pins it at commit `b265e83`. To update it, change the revision and the version string in `src/report.rs`, then rebuild and run the parity tests.

`src/events.rs`, `src/report.rs` and `src/rules.rs` are byte-identical in CrossBar, which pins the same tokscale-core revision. Change them in both repositories together; CrossBar's `script/compare_chronicles.py` checks them.

### Publishing updates

The app checks GitHub Releases for updates on launch and every 24 hours, and the menu bar also offers **Check for updates…**. Users choose whether to install and restart. The first updater-enabled version must be installed from the DMG manually.

When the updater signing key is available, `scripts/build-dmg.sh` also creates a signed updater archive, its `.sig`, and `latest.json` in `dist/`. Without the default key it builds the DMG only; an explicitly configured missing key is an error. Upload all four files (including the DMG) to the GitHub release tagged `v<version>`; publish the release only after every asset is present. Update the version in `Cargo.toml`, `tauri.conf.json`, and the root `package.json` together. The updater uses the `latest` GitHub release, so prereleases must not be published as the stable latest release.

The signing key is at `~/.config/chronicles/updater.key` by default, alongside its `.pub` file. Set `TAURI_SIGNING_PRIVATE_KEY_PATH` to use another path. Back up the private key securely: losing it prevents existing installations from accepting future updates. Never commit it or share it. This updater signature is separate from Apple's code signing and notarization; the current app remains ad hoc signed.
