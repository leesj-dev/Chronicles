# Changelog

## Unreleased

## 0.2.3

- Price past usage at the rate in effect on its date for the models whose price has changed: GPT-5.6, Claude 4.x and Sonnet 5.5, Gemini Flash and Gemini 4, and DeepSeek, with its peak hours.
- Price Flex requests, US-only inference, web searches, Claude fast mode's launch terms and the Priority and Flex tiers of Bedrock, MiniMax and Google where a log records them, and Claude Opus 5.6 fast mode.
- Update tokscale-core to 4.30.0. It reads migrated Aside sessions itself, prices long requests to GPT-6.1 Terra and GPT-6.3 Astra at the higher rate as a whole, and counts Antigravity requests that only its transcripts have.
- Drop the Copilot requests that VS Code cuts from its journal, which could count one request's tokens twice.
- Scale the hourly chart to the usual hourly usage, so that a quiet day no longer looks as busy as a heavy one.
- Show `gemini-4-helium` as Gemini Helium.

## 0.2.2

- Add a **sessions** metric to count distinct sessions across selected models, dates, and devices, with per-row session counts in CSV exports.
- Recover migrated Aside sessions from `bayside.sqlite`.

## 0.2.1

- Check for updates automatically and from the menu bar; install signed updates after confirmation.
- Choose a configured SSH alias from the dashboard to connect another Mac.
- Build with Rust 1.100.

## 0.2.0

- Add a macOS app: `scripts/build-dmg.sh` builds the engine with Tauri into `Chronicles.app` and a `.dmg`. The dashboard runs in the system WebKit view and is served in-process without a port. The app lives in the menu bar, and **Show in Dock** adds a Dock icon. The SwiftUI port in `macos/` is removed.
- New app icon, made in Icon Composer with a Liquid Glass version for macOS 26, plus a matching menu bar icon. The dashboard favicon is now a PNG render of the same icon.
- Remove the OpenUsage account-limits panel. The dashboard no longer contacts `127.0.0.1:6736`, `/api/usage` and HTML exports no longer carry `accountSnapshots`, and the engine drops its direct `reqwest` and `futures-util` dependencies.
- A running dashboard downloads prices again once they are an hour old, so newly published model prices apply without a restart.
- On macOS the dashboard server holds much less memory between scans.
- Load usage much faster: VS Code Copilot Chat history is read in parallel, and unchanged session files are no longer read again on each scan.
- After the first `sync`, the dashboard syncs the other Mac when it opens and when you press Refresh. Local records appear first, and a failed sync shows when the other Mac was last synced.
- Recover VS Code Copilot Chat requests the engine skips: tokens saved only in `result.usage` are counted and priced, and requests saved without token counts appear in request totals only.
- Replace the hand-drawn refresh icon with Lucide’s `refresh-cw`; its ISC notice is kept in `index.html`.
- Charge DeepSeek API usage half outside its peak hours, which since August 16, 2026 are weekdays 01:00–04:00 and 06:00–10:00 UTC except Chinese public holidays. `rules.rs` carries the holidays through 2027.
- Show DeepSeek Harness’s `deepseek-flash` usage as DeepSeek V4.1 Flash from September 10, 2026, resolved by the date of each record. Earlier usage stays unversioned.
- Apply published rates tokscale-core leaves out: Claude fast mode, Codex Ultrafast, GPT-5.5 Fast at 2.5x, and free Codex auto-review from October 6, 2026. The shared files `events.rs`, `report.rs` and `rules.rs` are identical in CrossBar.
- Count reasoning tokens in output and totals again; tokscale-core reports them apart from output.
- Replace the Python server with the Rust `chronicles` binary. Use `serve` for `server.py`, `export PATH` for `server.py --export PATH`, `sync` for `sync.py`, and `report` for the former standalone engine command.
- Remove Cursor usage collection, including automatic dashboard history and CSV import. Cursor usage is available only through its private dashboard API, which tokscale-core does not fetch.
- SSH sync runs the same collector on the other Mac and imports costs. Event IDs deduplicate usage across devices. Run sync again to price old imports.
- Remove the page-side price estimate and pricing feeds/snapshots. The engine provides per-message costs and replaces `--offline-pricing` with `--offline` for cached rates. The demo now carries fictional costs.
- Remove the Copilot response-rounds metric and the missing-token and legacy Antigravity notices, which only the deleted adapters produced.
- Show harnesses by display name from the server, including ones the page does not know; new harnesses start selected.
- Keep browser assets in `src/web/` and embed them in the Rust binary. Private data stays in the checkout when running from it.
- Revise setup, source coverage, architecture and development documentation.

- Unify seven history providers behind provider-specific adapters and a common ScanResult contract.
- Show only harnesses with loaded usage history; keep availability independent of chart filters.

- Match the official Nova slider and checkbox dimensions, icons and focus rings.
- Remove dropdown search while retaining listbox keyboard selection.
- Fix date-range pointer routing, coincident handles and selected-track alignment.
- Preserve model button nodes on toggle to avoid restarting hover transitions.
- Keep current filters intact if switching data sources fails.

- Use the original shadcn-html combobox markup and CSS; remove conflicting control padding and height overrides.
- Adapt the upstream shadcn-html combobox JavaScript and fix trigger re-click reopening.

- Apply Nova control density and content-measured chapter headers; hide empty source cards and all demo sources.
- Replace native dropdown menus with keyboard-accessible shadcn popover/listbox controls.
- Replace UI controls with vendored shadcn-html semantic tokens and components.
- Separate selected fills from keyboard focus rings; simplify all/none labels.
- Add all 11 OpenUsage app providers, with separate account-metric cards via its local API.
- Collect Grok CLI and OpenCode v1/v2 history.
- Preserve migration/copy deduplication, token bucket accounting and standalone offline exports.

## 0.1.0

- Local usage collection for Codex, Claude Code, macOS Copilot, and Antigravity.
- English daily timeline and ranked model chapters with shared colors and metrics.
- Harness/model multi-selection, all/none selection, and date sliders.
- Missing historical token coverage, request and response-round counts.
- SSH metadata imports, CSV, and self-contained HTML snapshots.
- System appearance, fictional demo, and collector/analytics checks.
