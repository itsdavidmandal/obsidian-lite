# TODO

## Setup (blocking)
- [ ] Install Tauri system libraries (`sudo apt install libwebkit2gtk-4.1-dev …`, see README)
- [ ] Install Rust (rustup)
- [ ] First build: `cd app && npm run tauri dev`, fix any compile errors
- [ ] Run tests: `cd app/src-tauri && cargo test`

## Next features
- [ ] Click `[[links]]` in the editor to open that note (create it if missing)
- [ ] New / rename / delete notes from the app (renames should update links)
- [ ] Quick switcher (`Ctrl+O`): fuzzy search by note name
- [ ] Watch the vault folder for outside changes (Rust `notify`, skip dot-folders + node_modules)
- [ ] Reading / preview mode (sanitize HTML)
- [ ] Show images and embeds (`![[image.png]]`)
- [ ] Tags (`#tag`) in the index + tag search
- [ ] Unlinked mentions via the FTS index (on demand, never on every note switch)

## Later
- [ ] Graph view: built only when opened, from the `links` table
- [ ] Settings (font size, theme, editor width)
- [ ] Virtualized file tree for very large vaults (~20k+ notes)
- [ ] Parallel file reads for the first index of huge vaults
- [ ] Plugins? Only if really needed, and isolated from the UI thread

## Project
- [ ] Add `docs/MANUAL.md` (user manual)
- [ ] Screenshot in README
- [ ] GitHub Actions: build + `cargo test` on push
- [ ] Release builds (`.deb`, `.AppImage`) on GitHub Releases
- [ ] Consider a name of its own (trademark)

## Done
- [x] Locate Obsidian install and copy its app code for reference (not published)
- [x] Analysis: why Obsidian is slow
- [x] `progress.md` conversation log + Stop hook
- [x] Tauri skeleton: vault picker, file tree, CodeMirror 6 editor, autosave, SQLite FTS search, backlinks
- [x] Published to GitHub (MIT): https://github.com/itsdavidmandal/obsidian-lite
