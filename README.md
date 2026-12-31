<p align="center"><img src="design/Chronicles.png" width="128" alt="Chronicles icon" /></p>

<h1 align="center">Chronicles</h1>

<p align="center"><b>Your AI usage story across models, harnesses, and time.</b></p>

Chronicles is an open-source, local-first dashboard for your AI coding history. It reads the usage records that Codex, Claude Code, Copilot, Antigravity and other harnesses already keep on your machine, prices every message, and shows how your model mix changed over time, across one Mac or two.

A single Rust binary, `chronicles`, collects the history and shows the dashboard, either as a macOS menu bar app or as a local web server. No account, no cloud service, no Python.

<table>
  <tr>
    <td width="33%" valign="top"><a href="docs/daily.png"><img src="docs/daily.png" alt="Daily timeline" /></a></td>
    <td width="33%" valign="top"><a href="docs/chapters.png"><img src="docs/chapters.png" alt="Model chapters" /></a></td>
    <td width="33%" valign="top"><a href="docs/race.png"><img src="docs/race.png" alt="Ranking race" /></a></td>
  </tr>
  <tr>
    <td valign="top"><b>Daily timeline</b>: usage per model, day by day or hour by hour</td>
    <td valign="top"><b>Model chapters</b>: how the mix shifts from one period to the next</td>
    <td valign="top"><b>Ranking race</b>: replay model rankings over time</td>
  </tr>
</table>

<sub>All screenshots show fictional demo records.</sub>

## Features

### Views

- **Daily timeline**: stacked daily bars per model with tooltips. Switch to **Hourly**, or click a bar, to inspect a single day hour by hour; arrows step through days inside the selected range.
- **Model chapters**: splits the range into chapters by model transitions, 7-day intervals, or calendar months. Circle area shows each model's total; the bar above compares daily averages on a shared scale, and badges show each harness's share.
- **Ranking race**: animates model rankings using the last 7 days, the last 30 days, or cumulative usage. Play, pause, scrub to a date, and choose 1x, 2x, or 4x speed.

### Controls

- **Metric**: requests, sessions, total/input/output tokens, cache read/write, or **estimated cost** in USD. Session totals count distinct sessions active within the selected filters. Model, day, and hour counts can overlap. CSV includes the distinct session count within each row. Run sync again to add session counts to older SSH imports.
- **Harnesses and models**: toggle each one or select/deselect all. Newly seen models are selected automatically; models you turn off stay off.
- **Device**: all devices, this device, or the Mac imported over SSH (see [Syncing another Mac](#syncing-another-mac)).
- **Exclude automatic reviews**: hides Codex auto-review calls (on by default).
- **Date range**: drag the range slider, pick dates from the calendars, or use the 7/30/90-day and all-time presets.
- **Export CSV**: the current selection, including estimated cost and the number of unpriced records.

The sidebar shows the total, daily (or hourly) average and model count for the current selection. The page follows the system light/dark appearance.

### macOS app

The app is the same `chronicles` binary built with [Tauri](https://tauri.app). It shows the dashboard in the system WebKit view and answers it in the same process, so it opens no network port.

- **Menu bar or Dock**: Chronicles lives in the menu bar. Turn on **Show in Dock** in its menu to add a Dock icon as well; the change applies immediately and is remembered.
- **Closing the window** keeps Chronicles in the menu bar. Choose **Quit Chronicles** to quit.
- **Syncing**: the app syncs another Mac the same way the web dashboard does.
- **Command line**: `Chronicles.app/Contents/MacOS/chronicles` is also the full command-line tool.

## Getting started

### Download the macOS app

Download `Chronicles-<version>-universal.dmg` from [Releases](https://github.com/leesj-dev/Chronicles/releases/latest), open it, and drag **Chronicles** into Applications. The same app runs on Apple silicon and Intel Macs.

The app checks for updates automatically and offers **Check for updates…** in its menu bar. You can choose when to install an update and restart. Versions before 0.2.1 need to be replaced manually once.

The app is not signed with an Apple Developer ID or notarized, so macOS blocks it the first time you open it. To allow it, either:

- try to open it once, then go to **System Settings → Privacy & Security** and click **Open Anyway**, or
- remove the download quarantine flag in Terminal:

  ```sh
  xattr -dr com.apple.quarantine /Applications/Chronicles.app
  ```

If you would rather not do that, build the app yourself as below. A build made on your own Mac opens without the warning.

### Build the macOS app yourself

You need **Rust 1.100** through [rustup](https://rustup.rs) (`engine/rust-toolchain.toml` selects it), Node.js, because the build script runs the Tauri CLI with `npx`, and [cargo-about](https://github.com/EmbarkStudios/cargo-about) (`cargo install --locked --features cli cargo-about`), which writes the bundled crates' licenses into the app. The first build downloads tokscale-core and takes a few minutes.

```sh
git clone https://github.com/leesj-dev/Chronicles.git
cd Chronicles
scripts/build-dmg.sh
open dist/Chronicles-*.dmg
```

Drag **Chronicles** into Applications and open it. See the [engine README](engine/README.md#macos-app) for build details.

### Run from the command line (macOS or Linux)

With Rust 1.100 installed as above, build and start the server from the checkout:

```sh
(cd engine && cargo build --release --locked)
engine/target/release/chronicles serve
```

Open [127.0.0.1:8768](http://127.0.0.1:8768/) in any modern browser. The first scan of a large history can take a while; later scans reuse caches.

### Try it with demo data

```sh
engine/target/release/chronicles serve --demo
```

If no local usage records are found, the dashboard falls back to the same fictional demo and says so.

## Data

### Supported sources

Collection runs in the Rust engine ([`engine/`](engine/README.md)), which uses the parsers and pricing of [tokscale-core](https://github.com/junhoyeo/tokscale).

| Harness | Notes |
| --- | --- |
| Codex | Sessions and archived sessions, including compressed archives |
| Claude Code | Response messages carrying usage |
| Copilot | Local history, including VS Code Chat requests that tokscale-core skips. Requests stored without token counts add to request totals only. |
| Antigravity (IDE extension and CLI, shown as one harness), Grok, OpenCode | Read by the engine |
| Aside, Gemini CLI, Amp and others | Any local history tokscale-core can parse, shown with the engine's display names |

Duplicates across copies, forks and synced devices are merged by the engine's dedup keys. Deleted or unpreserved records cannot be recovered. Cursor keeps usage only behind its private dashboard API, so Chronicles omits it.

### How records are counted

- **Requests** count each message the engine reads, so a harness that logs every turn and one that logs every model call are not directly comparable.
- **Tokens** keep cached input apart from uncached input; output includes reasoning tokens.
- **Estimated cost** is an API-equivalent figure in USD at the rates in effect on the date of use where known and at current rates otherwise, or the amount the source recorded. It is not a bill, and records without a price are counted in a coverage note.
- **Chapters** start when a model reaches 3 records and 0.5% of requests, at least 7 days after the previous one. Daily averages include idle days.
- **Dates** follow the system timezone. To override it, set an IANA name and restart:

  ```sh
  CHRONICLES_TIMEZONE=Asia/Seoul engine/target/release/chronicles serve
  ```

### Where data lives

The macOS app and an installed binary keep their data in `~/Library/Application Support/Chronicles` on macOS, or `${XDG_DATA_HOME:-$HOME/.local/share}/Chronicles` on Linux. Run from a checkout, Chronicles uses `.local/` (gitignored) instead: tokscale caches in `.local/engine` and the SSH import in `.local/imports/macmini.json`. Set `TOKSCALE_CONFIG_DIR` to move the cache.

## Syncing another Mac

Chronicles can merge the history of a second Mac over SSH. Set up an SSH host with batch (non-interactive) authentication that runs macOS on the same architecture. Choose an SSH alias under **Device** to connect it. Alternatively run:

```sh
engine/target/release/chronicles sync --host YOUR_SSH_HOST
```

Sync copies the local binary to `~/.cache/chronicles/chronicles` on the remote when its SHA-256 differs, runs `chronicles report` there, and converts the result with the same code as the local scan, so shared events merge. Only normalized usage counters and costs are saved; conversation text and credentials never leave the remote. One remote is supported at a time, and syncing another host replaces it. The default host is `macmini`.

The dashboard syncs the same host again whenever it opens and when you press Refresh. Local records appear first and the page updates when the remote arrives. If a sync fails, the header shows the error or when the other Mac was last synced; hover for the reason. Demo mode never syncs.

## Command-line reference

```text
chronicles serve  [--port 8768] [--demo] [--offline] [--web-dir DIR]
chronicles export PATH [--demo] [--offline]
chronicles sync   [--host macmini] [--offline]
chronicles report [--offline] [--clients a,b] [--exclude a,b] [--home DIR]
chronicles --list-clients
```

`--offline` prices from cached rates only. See the [engine README](engine/README.md) for the report format and collection details.

### Standalone HTML

```sh
engine/target/release/chronicles export exports/Chronicles.html
engine/target/release/chronicles export exports/demo.html --demo
```

The file opens directly in a browser and works offline with all views and filters. It embeds the full exported record set, costs and hourly data, so keep personal snapshots private unless you mean to share them.

## Development

```text
engine/      Rust crate: collector, HTTP server, export, SSH sync, macOS app
src/web/     Embedded HTML, CSS, vanilla JavaScript and analytics
design/      App icon (Icon Composer document), menu bar icon and favicon
scripts/     macOS app and DMG build
examples/    Fictional demo records
tests/       JavaScript tests
docs/        Screenshots
```

Serve browser assets from disk while you work with `serve --web-dir src/web`; rebuild the binary to pick up changes to embedded assets and demo data. Node.js 20+ runs the checks:

```sh
npm run check
node --test tests/
(cd engine && cargo test --locked)
(cd engine && cargo test --locked --features desktop)   # macOS app
```

Rust tests use fictional reports, an isolated home and fake SSH commands. The app icon is an [Icon Composer](https://developer.apple.com/icon-composer/) document with a Liquid Glass version for macOS 26 and a flat fallback for earlier releases. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Privacy

The macOS app serves the dashboard inside its own process without opening a port. The command-line server binds only to loopback, validates the `Host` header, serves an explicit asset allowlist, and sets a same-origin content policy. Starting a sync requires a custom request header, so other sites cannot trigger SSH. There are no analytics, external fonts, remote scripts, or conversation uploads.

## License

[MIT](LICENSE).

Chronicles builds on these projects:

- [tokscale-core](https://github.com/junhoyeo/tokscale) by Junho Yeo (MIT) parses local history and prices each message.
- [Tauri](https://github.com/tauri-apps/tauri) (MIT/Apache-2.0) runs the macOS app.
- [Geist](https://github.com/vercel/geist-font) (SIL Open Font License 1.1) is the dashboard typeface.
- [shadcn-html](https://github.com/codylindley/shadcn-html) (MIT; notice in `src/web/shadcn.css`) provides the controls, styled after [shadcn/ui](https://github.com/shadcn-ui/ui/blob/main/apps/v4/registry/styles/style-nova.css)'s Nova style.
- [Lucide](https://github.com/lucide-icons/lucide) (ISC; notice in `src/web/index.html`) provides the refresh icon.

The macOS app ships the licenses of all its Rust dependencies in `Chronicles.app/Contents/Resources/ThirdPartyNotices.txt`.
