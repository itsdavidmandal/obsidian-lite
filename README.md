# obsidian-lite

A small, fast markdown notes app that works on a folder of `.md` files (a "vault"), in the spirit of Obsidian but built to stay light on big vaults.

![Obsidian Lite showing the demo vault](docs/screenshot.png)

> Not affiliated with or endorsed by Obsidian. No Obsidian code is used.

## Why it stays fast

- **Only the open note lives in memory.** Everything else is in a SQLite index on disk.
- **The UI never waits on indexing.** The note list shows instantly; indexing runs in the background, reading files in parallel.
- **Nothing is rescanned.** Reopening a vault only re-reads files whose size or modified time changed, and saving a note only re-indexes that note.
- **Backlinks, search and tags are database lookups** (SQLite FTS5), not scans of every file. Unlinked mentions and the graph are only computed when you open them.
- **Ignored folders really are ignored.** `.git`, `.obsidian`, `.trash` and `node_modules` are never listed, indexed or watched.
- **Small and native.** Built with [Tauri](https://tauri.app) (Rust + the system webview) instead of a bundled Chromium. The UI is about 0.5 MB of JavaScript.

## Features

- Markdown editor ([CodeMirror 6](https://codemirror.net)) with autosave
- `[[Wiki links]]`: Ctrl+click to open, missing notes are created, renames update links
- Reading mode with tables, task lists, footnotes and `![[image]]` embeds
- Full-text search, `#tag` search (inline and frontmatter tags)
- Backlinks and unlinked mentions
- Quick switcher, graph view, new / rename / move / delete (to `.trash`)
- Picks up changes made by other apps, git or sync
- Light / dark theme, font size, editor width

Full guide: **[docs/MANUAL.md](docs/MANUAL.md)**

| Keys | Does |
|---|---|
| `Ctrl+O` | Find or create a note |
| `Ctrl+N` | New note |
| `Ctrl+E` | Reading / editing |
| `Ctrl+G` | Graph |
| `Ctrl+,` | Settings |

## Install

Download a `.deb` or `.AppImage` from [Releases](https://github.com/itsdavidmandal/obsidian-lite/releases), or build it yourself:

## Run it

Needs [Node.js](https://nodejs.org) 20+ and [Rust](https://rustup.rs). On Linux, also Tauri's system libraries (Ubuntu/Debian):

```bash
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

Other platforms: see [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```bash
cd app
npm install
npm run tauri dev                      # run in development
npm run tauri dev -- -- "$PWD/../docs/demo-vault"   # ...on the demo vault
npm run tauri build                    # build installers into src-tauri/target/release/bundle
(cd src-tauri && cargo test)
```

## Layout

```
app/
├── index.html, src/main.ts   the UI (TypeScript, no framework); src/graph.ts is the graph view
└── src-tauri/src/main.rs     the backend: files, SQLite index, search, links, tags, watcher, preview
docs/
├── MANUAL.md                 user guide
└── demo-vault/               a small vault to try things on
```

Releases: push a tag like `v0.2.0` (matching `version` in `app/src-tauri/tauri.conf.json`) and GitHub Actions publishes the installers.

## License

[MIT](LICENSE)
