# obsidian-lite

A small, fast markdown notes app that works on a folder of `.md` files (a "vault"), in the spirit of Obsidian but built to stay light on big vaults.

> Early skeleton. Not affiliated with or endorsed by Obsidian. No Obsidian code is used.

## Why it should stay fast

- **Only the open note lives in memory.** Everything else is in a SQLite index on disk.
- **The UI never waits on indexing.** The note list shows instantly; indexing runs in the background.
- **Nothing is rescanned.** Reopening a vault only re-reads files whose size or modified time changed, and saving a note only re-indexes that note.
- **Backlinks and search are database lookups** (SQLite FTS5), not scans of every file.
- **Small and native.** Built with [Tauri](https://tauri.app) (Rust + the system webview) instead of a bundled Chromium. The UI is about 0.5 MB of JavaScript.

## Features so far

- Open a vault folder (remembers the last vault and note)
- File tree (skips `.git`, `.obsidian`, `.trash`, `node_modules`)
- Markdown editor ([CodeMirror 6](https://codemirror.net)) with autosave
- Full-text search across titles and note text
- Backlinks panel for `[[wiki links]]`

Next up: clickable `[[links]]`, a quick switcher, new/rename/delete notes, watching the folder for outside changes.

## Run it

Needs [Node.js](https://nodejs.org) 20+ and [Rust](https://rustup.rs). On Linux, also Tauri's system libraries (Ubuntu/Debian):

```bash
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

Other platforms: see [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```bash
cd app
npm install
npm run tauri dev        # run in development
npm run tauri build      # build an installable app
(cd src-tauri && cargo test)
```

## Layout

```
app/
├── index.html, src/        the UI (TypeScript, no framework)
└── src-tauri/src/main.rs   the backend: files, SQLite index, search, backlinks
```

## License

[MIT](LICENSE)
