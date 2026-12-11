# TODO

## Setup
- [x] First build: done on GitHub Actions (every push builds the app and launches it)
- [x] Run tests: 6 Rust tests pass in CI, plus an end-to-end run of the real app (switcher, rename + link update, outside edits, `#tag` search, delete to `.trash`)
- [x] Just *using* the app needs no setup: run the `.AppImage` or install the `.deb` from Releases
- [ ] **Your step, only for developing on this machine:** install Tauri's system libraries (`sudo apt install libwebkit2gtk-4.1-dev …`, see README) and Rust (rustup). Both need you: one asks for your password, and my Rust install attempt was blocked.

## Next features
- [x] Click `[[links]]` in the editor to open that note (Ctrl+click; creates it if missing)
- [x] New / rename / delete notes from the app (renames update links; delete moves to `.trash`)
- [x] Quick switcher (`Ctrl+O`): fuzzy search by note name, Shift+Enter creates
- [x] Watch the vault folder for outside changes (one watch per folder, skips dot-folders + node_modules)
- [x] Reading / preview mode (`Ctrl+E`; raw HTML is shown as text, never run)
- [x] Show images and embeds (`![[image.png]]`; `![[Note]]` becomes a link)
- [x] Tags (`#tag` + frontmatter `tags:`) in the index + `#tag` search
- [x] Unlinked mentions via the FTS index (only when the section is open)

## Later
- [x] Graph view (`Ctrl+G`): built only when opened, from the `links` table
- [x] Settings (`Ctrl+,`): theme, font size, editor width
- [x] Big vaults: folders render their contents only when opened + `content-visibility` on rows (a true virtual list only if a single folder holds ~20k notes)
- [x] Parallel file reads for the first index (up to 8 reader threads, one SQLite writer)
- [x] Plugins? **Decided: no plugin system for now.** Plugins running in the UI thread are one of the main reasons Obsidian gets slow. Revisit only for a concrete need, and then run them in a worker.

## Project
- [x] `docs/MANUAL.md` (user manual)
- [x] Screenshot in README (taken by CI from the real app)
- [x] GitHub Actions: frontend build, `cargo test`, app build, launch + UI smoke test on every push
- [x] Release builds (`.deb`, `.AppImage`) on GitHub Releases: v0.1.0 published, push a `v*` tag for the next one
- [x] Consider a name of its own: shortlist below, **your call** (renaming the GitHub repo keeps redirects)
  - **Quill**: short and about writing (check for clashes)
  - **Lodestone**: a natural magnet that guides, a stone like obsidian
  - **Basalt**: also volcanic rock, a quiet nod to the origin
  - **Marginalia**: notes in the margins

## Done (earlier)
- [x] Locate Obsidian install and copy its app code for reference (not published)
- [x] Analysis: why Obsidian is slow
- [x] `progress.md` conversation log + Stop hook
- [x] Tauri skeleton: vault picker, file tree, CodeMirror 6 editor, autosave, SQLite FTS search, backlinks
- [x] Published to GitHub (MIT): https://github.com/itsdavidmandal/obsidian-lite

## Ideas for next round
- [ ] Jump to `#heading` when opening `[[Note#heading]]`
- [ ] Show attachments (images, PDFs) in the file tree
- [ ] Windows / macOS builds (needs `.ico` / `.icns` icons + a build matrix)
- [ ] Barnes–Hut graph layout if graphs get big (current one is smooth to ~2k notes)
