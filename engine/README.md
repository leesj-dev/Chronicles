# Chronicles Rust crate

The `chronicles` binary collects usage with tokscale-core, serves the embedded web dashboard, exports standalone HTML, and syncs another Mac over SSH. See the [project README](../README.md) for setup and data locations.

## Build and run

Requires Rust 1.98. The local `rust-toolchain.toml` selects it through rustup.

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

## tokscale-core dependency

Parsing and pricing come from `tokscale-core`, the MIT-licensed library of the [tokscale](https://github.com/junhoyeo/tokscale) project by Junho Yeo. `Cargo.toml` pins it at commit `b265e83`. To update it, change the revision and the version string in `src/report.rs`, then rebuild and run the parity tests.

`src/events.rs`, `src/report.rs` and `src/rules.rs` are byte-identical in CrossBar, which pins the same tokscale-core revision. Change them in both repositories together; CrossBar's `script/compare_chronicles.py` checks them.
