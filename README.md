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
- Reading mode with tables, task lists, footnotes, `![[image]]` embeds and YouTube thumbnails (`![](youtube link)`, opens in the browser)
- Full-text search, `#tag` search (inline and frontmatter tags)
- Backlinks and unlinked mentions
- Quick switcher, graph view, new / rename / move / delete (to `.trash`)
- Right-click a folder to create a note or folder inside it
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

## How it stores data

Your notes are only ever plain `.md` files in your vault folder. Everything else is a **search index**: a SQLite database the app can throw away and rebuild at any time.

```mermaid
flowchart LR
    subgraph Vault["Your vault folder"]
        MD["Notes<br/>(.md files)"]
        TR[".trash/"]
    end
    subgraph App["Obsidian Lite"]
        UI["Window<br/>editor, file tree, search, graph<br/>(TypeScript)"]
        BE["Backend<br/>(Rust)"]
        W["Folder watcher"]
        IDX["Background indexer"]
    end
    DB[("Index<br/>index-….db<br/>(SQLite)")]

    UI -- "open, save, rename, delete" --> BE
    UI -- "search, backlinks, tags, graph" --> BE
    BE -- "read / write files" --> MD
    BE -- "delete = move here" --> TR
    BE -- "update that note's rows,<br/>one query per lookup" --> DB
    MD -- "changed by other apps" --> W
    W -- "after 300 ms of quiet" --> IDX
    IDX -- "re-read changed files only" --> MD
    IDX -- "write rows" --> DB
    IDX -. "indexed: new file list" .-> UI
```

| What | Where |
|---|---|
| Notes | Your vault folder. The app only writes the notes themselves, plus a `.trash` folder when you delete one. |
| Index | `~/.local/share/dev.obsidianlite.app/index-<hash>.db`, one per vault, outside the vault so it never gets synced |
| Settings, last vault, last note | The app's local storage |

### What's inside the index

| Table | One row per | Columns | Used for |
|---|---|---|---|
| `notes` | note | `id`, `path` (vault-relative), `mtime`, `size` | Knowing which files changed since last time |
| `links` | `[[link]]` in a note | `src` (path of the linking note), `dst` (linked name, lower-case) | Backlinks, the graph, updating links on rename |
| `tags` | tag on a note | `src` (path), `tag` (lower-case) | `#tag` search |
| `fts` | note | `title`, `body`, with `rowid` = `notes.id` | Full-text search and unlinked mentions (SQLite FTS5) |

```mermaid
erDiagram
    notes ||--|| fts : "rowid = id"
    notes ||--o{ links : "src = path"
    notes ||--o{ tags : "src = path"
    notes {
        int id PK
        text path UK "vault-relative, e.g. Projects/Plan.md"
        int mtime "last modified, ms"
        int size "bytes"
    }
    links {
        text src "path of the linking note"
        text dst "linked name, lower-case"
    }
    tags {
        text src "path of the note"
        text tag "lower-case, e.g. project/x"
    }
    fts {
        text title "file name"
        text body "full text, FTS5"
    }
```

`links.dst` stores the linked **name**, not a path: `[[Projects/Plan#Goals|my plan]]` is stored as `plan`, because Obsidian links by file name. `links` and `tags` have indexes on both columns, so lookups stay fast in big vaults.

### How a note becomes rows

- **Save:** the file is written, then only that note's rows are replaced: its `notes` row, its `fts` text, its `links` and its `tags`.
- **Create:** the new file is created only if no file with that name exists, so nothing is ever overwritten, then the note is indexed (empty).
- **Rename / move:** the file is moved and re-indexed under its new path. If its name changed, the `links` table finds every note that links to the old name, and those `[[links]]` are rewritten, keeping any `#heading` and `|alias`. This is skipped if another note still has the old name, since those links might mean that note.
- **Delete:** the file moves to `.trash` and its rows are removed.
- **Lookups:** each one is a single query.
  - Backlinks: `links` where `dst` is this note's name
  - Search: `fts MATCH` with each word as a prefix
  - `#tag`: `tags` by prefix
  - Unlinked mentions: an `fts` phrase search on the note's name, minus the notes that already link to it
  - Graph: `notes` + `links`, matched up by name

### How the index stays in sync with the disk

- **Opening a vault:** the folder is scanned (skipping dot-folders like `.git`, `.obsidian`, `.trash`, and `node_modules`) and the note list shows straight away. Then, in the background:
  - each file's `mtime` and `size` are compared with the `notes` table, and only changed files are read
  - changed files are read by up to 8 threads in parallel, and one thread writes them in a single transaction
  - rows for files that no longer exist are removed
- **Changes from other apps** (another editor, git pull, sync): every folder in the vault has its own file watcher, so ignored folders cost nothing. After a burst of changes goes quiet for 300 ms, the same check runs again: rescan, then re-index only what changed.
- **App updates:** the database records a schema version (`PRAGMA user_version`). If a new version of the app changes the tables, the old index is dropped and rebuilt from the notes.
- The database runs in WAL mode, so a save can happen while the background indexer is writing.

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
