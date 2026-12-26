// Obsidian Lite backend: list notes, read/write them, and keep a SQLite index
// (full-text search, links, tags) so nothing has to be held in RAM or rescanned.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use notify::{EventKind, RecursiveMode, Watcher};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, thread};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// Bump when the index tables change: old index files are then rebuilt from scratch.
const SCHEMA: i64 = 2;

struct Open {
    root: PathBuf,
    db: PathBuf,
    watcher: mpsc::Sender<Msg>,
}

#[derive(Default)]
struct Vault(Mutex<Option<Open>>);

enum Msg {
    Changed,
    Stop,
}

#[derive(Serialize)]
struct Hit {
    path: String,
    snippet: String,
}

#[derive(Serialize)]
struct Opened {
    root: String,
    files: Vec<String>,
    empty_dirs: Vec<String>,
}

#[derive(Serialize, Clone)]
struct Indexed {
    root: String,
    files: Vec<String>,
    empty_dirs: Vec<String>,
    changed: Vec<String>,
}

#[derive(Serialize)]
struct Graph {
    nodes: Vec<String>,
    edges: Vec<(usize, usize)>,
}

type Res<T> = Result<T, String>;
fn err(e: impl ToString) -> String {
    e.to_string()
}

// ---------- reading the vault ----------

type Files = Vec<(String, i64, i64)>; // (relative path, mtime ms, size)

/// Every .md file, every folder (to watch) and the empty folders (shown in the tree, so a new
/// folder appears before it has notes). Skips dot-folders (.git, .obsidian, .trash) and
/// node_modules; doesn't follow symlinked folders.
fn scan(root: &Path) -> (Files, HashSet<PathBuf>, Vec<String>) {
    fn walk(root: &Path, dir: &Path, files: &mut Files, dirs: &mut HashSet<PathBuf>, empty: &mut Vec<String>) {
        dirs.insert(dir.to_path_buf());
        let Ok(entries) = fs::read_dir(dir) else { return };
        let rel = |p: &Path| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let mut is_empty = true;
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !skip_dir(&name) {
                    is_empty = false;
                    walk(root, &e.path(), files, dirs, empty);
                }
            } else if !name.starts_with('.') {
                is_empty = false;
                if name.ends_with(".md") {
                    let Ok(m) = e.metadata() else { continue };
                    files.push((rel(&e.path()), mtime(&m), m.len() as i64));
                }
            }
        }
        if is_empty && dir != root {
            empty.push(rel(dir));
        }
    }
    let (mut files, mut dirs, mut empty) = (vec![], HashSet::new(), vec![]);
    walk(root, root, &mut files, &mut dirs, &mut empty);
    files.sort();
    empty.sort();
    (files, dirs, empty)
}

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules"
}

fn mtime(m: &fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

/// A file anywhere in the vault by name ("pic.png") or vault path ("img/pic.png"), like Obsidian embeds.
// ponytail: walks the vault per lookup; index attachments too if previews with many embeds get slow
fn find_file(root: &Path, name: &str) -> Option<PathBuf> {
    let direct = root.join(name);
    if Path::new(name).components().all(|c| matches!(c, Component::Normal(_))) && direct.is_file() {
        return Some(direct);
    }
    let want = Path::new(name).file_name()?;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && !skip_dir(&e.file_name().to_string_lossy()) {
                stack.push(e.path());
            } else if ft.is_file() && e.file_name() == want {
                return Some(e.path());
            }
        }
    }
    None
}

/// Turn a vault-relative path from the UI into a real path, refusing anything that escapes the vault.
fn resolve(root: &Path, rel: &str) -> Res<PathBuf> {
    let p = Path::new(rel);
    if !rel.ends_with(".md") || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("Not a note path: {rel}"));
    }
    Ok(root.join(p))
}

/// A folder path inside the vault: plain names only, and not one the tree hides (dot-folders...).
fn resolve_dir(root: &Path, rel: &str) -> Res<PathBuf> {
    let p = Path::new(rel);
    if rel.trim().is_empty() || !p.components().all(|c| matches!(c, Component::Normal(n) if !skip_dir(&n.to_string_lossy()))) {
        return Err(format!("Not a folder name: {rel}"));
    }
    Ok(root.join(p))
}

// ---------- parsing notes ----------

/// The name part of a [[link]] target, lower-cased: "dir/Note.md#Head" -> "note".
fn link_name(target: &str) -> String {
    let target = target.split(['|', '#']).next().unwrap_or("").trim();
    target.rsplit('/').next().unwrap_or("").trim_end_matches(".md").to_lowercase()
}

/// Lower-cased note names this text links to: [[Note]], [[folder/Note|alias]], [[Note#heading]].
fn links(text: &str) -> Vec<String> {
    text.split("[[")
        .skip(1)
        .filter_map(|s| Some(link_name(&s[..s.find("]]")?])))
        .filter(|n| !n.is_empty())
        .collect()
}

/// Rewrite [[links]] that point at note name `old` to point at `new`, keeping #headings and |aliases.
/// Returns None when nothing changed.
fn relink(text: &str, old: &str, new: &str) -> Option<String> {
    let (mut out, mut rest, mut changed) = (String::with_capacity(text.len()), text, false);
    while let Some(i) = rest.find("[[") {
        out.push_str(&rest[..i + 2]);
        rest = &rest[i + 2..];
        let Some(j) = rest.find("]]") else { break };
        let inner = &rest[..j];
        let cut = inner.find(['|', '#']).unwrap_or(inner.len());
        if link_name(inner) == old {
            out.push_str(new);
            out.push_str(&inner[cut..]);
            changed = true;
        } else {
            out.push_str(inner);
        }
        rest = &rest[j..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// Lower-cased tags: inline #tag / #nested/tag (not inside ``` code blocks, not all digits),
/// plus `tags:` in YAML frontmatter (`tags: [a, b]`, `tags: a, b`, or a `- a` list).
fn tags(text: &str) -> Vec<String> {
    let mut out = vec![];
    let ok = |t: &str| !t.is_empty() && !t.chars().all(|c| c.is_ascii_digit());
    let mut lines = text.lines().peekable();

    if lines.peek() == Some(&"---") {
        lines.next();
        let mut in_tags = false;
        for line in lines.by_ref() {
            if line == "---" {
                break;
            }
            if let Some(v) = line.strip_prefix("tags:") {
                in_tags = v.trim().is_empty();
                out.extend(v.split(|c| matches!(c, ',' | '[' | ']' | ' ')).map(|t| t.trim_matches(['"', '\'', '#'])).filter(|t| ok(t)).map(str::to_lowercase));
            } else if let (true, Some(v)) = (in_tags, line.trim_start().strip_prefix("- ")) {
                let t = v.trim().trim_matches(['"', '\'', '#']);
                if ok(t) {
                    out.push(t.to_lowercase());
                }
            } else {
                in_tags = false;
            }
        }
    }

    let mut fence = false;
    for line in lines {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        if fence {
            continue;
        }
        for (i, _) in line.match_indices('#') {
            if i > 0 && !line[..i].ends_with(char::is_whitespace) {
                continue; // "a#b", URL fragments, "##"
            }
            let t: String = line[i + 1..].chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/')).collect();
            if ok(&t) {
                out.push(t.to_lowercase());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A note's link name: "folder/My Note.md" -> "my note" (Obsidian links by file name).
fn stem(rel: &str) -> String {
    Path::new(rel).file_stem().map_or(String::new(), |s| s.to_string_lossy().to_lowercase())
}

// ---------- index ----------

fn db(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    c.busy_timeout(Duration::from_secs(5))?; // a save can wait while the indexer writes
    c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
    c.pragma_update(None, "synchronous", "NORMAL")?;
    let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != SCHEMA {
        c.execute_batch("DROP TABLE IF EXISTS notes; DROP TABLE IF EXISTS links; DROP TABLE IF EXISTS tags; DROP TABLE IF EXISTS fts;")?;
        c.pragma_update(None, "user_version", SCHEMA)?;
    }
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS notes(id INTEGER PRIMARY KEY, path TEXT UNIQUE, mtime INTEGER, size INTEGER);
         CREATE TABLE IF NOT EXISTS links(src TEXT, dst TEXT);
         CREATE TABLE IF NOT EXISTS tags(src TEXT, tag TEXT);
         CREATE INDEX IF NOT EXISTS links_src ON links(src);
         CREATE INDEX IF NOT EXISTS links_dst ON links(dst);
         CREATE INDEX IF NOT EXISTS tags_src ON tags(src);
         CREATE INDEX IF NOT EXISTS tags_tag ON tags(tag);
         CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(title, body);",
    )?;
    Ok(c)
}

fn index_note(c: &Connection, rel: &str, mtime: i64, size: i64, text: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO notes(path, mtime, size) VALUES(?1, ?2, ?3)
         ON CONFLICT(path) DO UPDATE SET mtime = ?2, size = ?3",
        params![rel, mtime, size],
    )?;
    let id: i64 = c.query_row("SELECT id FROM notes WHERE path = ?1", [rel], |r| r.get(0))?;
    c.execute("DELETE FROM fts WHERE rowid = ?1", [id])?;
    c.execute("INSERT INTO fts(rowid, title, body) VALUES(?1, ?2, ?3)", params![id, stem(rel), text])?;
    c.execute("DELETE FROM links WHERE src = ?1", [rel])?;
    for dst in links(text) {
        c.execute("INSERT INTO links(src, dst) VALUES(?1, ?2)", params![rel, dst])?;
    }
    c.execute("DELETE FROM tags WHERE src = ?1", [rel])?;
    for tag in tags(text) {
        c.execute("INSERT INTO tags(src, tag) VALUES(?1, ?2)", params![rel, tag])?;
    }
    Ok(())
}

fn remove_note(c: &Connection, rel: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM fts WHERE rowid = (SELECT id FROM notes WHERE path = ?1)", [rel])?;
    c.execute("DELETE FROM notes WHERE path = ?1", [rel])?;
    c.execute("DELETE FROM links WHERE src = ?1", [rel])?;
    c.execute("DELETE FROM tags WHERE src = ?1", [rel])?;
    Ok(())
}

/// Bring the index in line with the disk. Only files whose mtime/size changed are read
/// (in parallel), so reopening a vault is nearly free. Returns the re-indexed paths.
fn index_all(root: &Path, db_path: &Path, files: &Files) -> rusqlite::Result<Vec<String>> {
    let mut c = db(db_path)?;
    let tx = c.transaction()?;
    let known: HashMap<String, (i64, i64)> = tx
        .prepare("SELECT path, mtime, size FROM notes")?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<Result<_, _>>()?;
    let todo: Vec<_> = files.iter().filter(|(rel, m, s)| known.get(rel) != Some(&(*m, *s))).collect();

    // Reader threads load files; this thread writes them to SQLite (one writer, one transaction).
    // The bounded channel keeps at most 64 files in memory at a time.
    let mut changed = vec![];
    let (send, recv) = mpsc::sync_channel(64);
    let threads = thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    thread::scope(|s| -> rusqlite::Result<()> {
        for chunk in todo.chunks(todo.len().div_ceil(threads).max(1)) {
            let send = send.clone();
            s.spawn(move || {
                for f in chunk {
                    if let Ok(text) = fs::read_to_string(root.join(&f.0)) {
                        if send.send((*f, text)).is_err() {
                            return; // writer stopped on an error
                        }
                    }
                }
            });
        }
        drop(send);
        for ((rel, m, s), text) in recv {
            index_note(&tx, rel, *m, *s, &text)?;
            changed.push(rel.clone());
        }
        Ok(())
    })?;

    let on_disk: HashSet<&str> = files.iter().map(|f| f.0.as_str()).collect();
    for rel in known.keys().filter(|p| !on_disk.contains(p.as_str())) {
        remove_note(&tx, rel)?;
    }
    tx.commit()?;
    Ok(changed)
}

/// Background thread per open vault: index, then re-index whenever files change on disk
/// (edits from other apps, git pull, sync). Watches each folder on its own, so ignored
/// folders like .git and node_modules cost nothing.
fn watch_vault(app: AppHandle, root: PathBuf, db_path: PathBuf, send: mpsc::Sender<Msg>, recv: mpsc::Receiver<Msg>) {
    let mut watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        if e.is_ok_and(|e| !matches!(e.kind, EventKind::Access(_))) {
            let _ = send.send(Msg::Changed);
        }
    })
    .map_err(|e| eprintln!("file watching unavailable: {e}"))
    .ok();
    let mut watched = HashSet::new();
    loop {
        let (files, dirs, empty_dirs) = scan(&root);
        if let Some(w) = watcher.as_mut() {
            for d in dirs.difference(&watched) {
                let _ = w.watch(d, RecursiveMode::NonRecursive);
            }
            for d in watched.difference(&dirs) {
                let _ = w.unwatch(d);
            }
            watched = dirs;
        }
        match index_all(&root, &db_path, &files) {
            Ok(changed) => {
                let files = files.into_iter().map(|f| f.0).collect();
                let _ = app.emit("indexed", Indexed { root: root.to_string_lossy().into_owned(), files, empty_dirs, changed });
            }
            Err(e) => eprintln!("indexing failed: {e}"),
        }
        // Wait for a change, then until things are quiet for 300 ms (saves come in bursts).
        if !matches!(recv.recv(), Ok(Msg::Changed)) {
            return;
        }
        loop {
            match recv.recv_timeout(Duration::from_millis(300)) {
                Ok(Msg::Changed) => continue,
                Err(RecvTimeoutError::Timeout) => break,
                _ => return,
            }
        }
    }
}

// ---------- markdown preview ----------

/// The video id of a YouTube link (watch, youtu.be, shorts, embed), if it is one.
fn youtube_id(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.strip_prefix("www.").or_else(|| rest.strip_prefix("m.")).unwrap_or(rest);
    let id = match ["youtu.be/", "youtube.com/shorts/", "youtube.com/embed/"].iter().find_map(|p| rest.strip_prefix(p)) {
        Some(id) => id,
        None => rest.strip_prefix("youtube.com/watch?")?.split('&').find_map(|kv| kv.strip_prefix("v="))?,
    };
    let id = id.split(['?', '&', '#', '/']).next()?;
    // only id characters, so it is safe to put in the HTML as is
    (!id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(id)
}

/// Markdown to HTML for reading mode. Raw HTML in notes is shown as text, never run, and links
/// are rewritten so the UI can route them: `wiki:Note` (open note), `embed:/abs/path` (vault image),
/// http(s)/mailto (system browser). Other schemes become "#".
fn render(root: &Path, text: &str) -> String {
    use pulldown_cmark::{html, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
    const IMAGE: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif"];

    let has_scheme = |d: &str| d.split('/').next().is_some_and(|s| s.contains(':'));
    let link = |t: LinkType, d: CowStr<'_>| -> String {
        match () {
            _ if matches!(t, LinkType::WikiLink { .. }) => format!("wiki:{d}"),
            _ if ["http://", "https://", "mailto:"].iter().any(|p| d.starts_with(p)) || d.starts_with('#') => d.to_string(),
            _ if !has_scheme(&d) => format!("wiki:{d}"), // [text](Other%20note.md)
            _ => "#".into(),
        }
    };
    let image = |d: CowStr<'_>| -> Option<String> {
        if d.starts_with("https://") || d.starts_with("http://") {
            return Some(d.to_string());
        }
        let ext = Path::new(&*d).extension()?.to_string_lossy().to_lowercase();
        let name = d.replace("%20", " ");
        IMAGE.contains(&ext.as_str()).then(|| find_file(root, &name)).flatten().map(|p| format!("embed:{}", p.display()))
    };

    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let (mut in_meta, mut note_embed, mut video) = (false, false, false);
    let events = Parser::new_ext(text, opts).filter_map(|ev| {
        Some(match ev {
            Event::Start(Tag::MetadataBlock(_)) => {
                in_meta = true;
                return None;
            }
            Event::End(TagEnd::MetadataBlock(_)) => {
                in_meta = false;
                return None;
            }
            _ if in_meta => return None, // frontmatter isn't shown
            Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                Event::Start(Tag::Link { dest_url: link(link_type, dest_url).into(), link_type, title, id })
            }
            // ![](youtube link) -> its thumbnail, opening the video in the browser; alt text dropped.
            // ponytail: no inline player: YouTube refuses to play (error 153) without a Referer, and a
            // tauri:// page sends none. Inline playback needs an http(s) page hosting the player.
            Event::Start(Tag::Image { ref dest_url, .. }) if youtube_id(dest_url).is_some() => {
                video = true;
                let id = youtube_id(dest_url).unwrap();
                Event::InlineHtml(format!(r#"<a class="video" href="https://www.youtube.com/watch?v={id}" title="Play on YouTube"><img src="https://i.ytimg.com/vi/{id}/hqdefault.jpg" alt="YouTube video"></a>"#).into())
            }
            Event::End(TagEnd::Image) if video => {
                video = false;
                return None;
            }
            _ if video => return None,
            // ![[pic.png]] / ![](pic.png) -> the vault file; ![[Other note]] -> a link to it
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => match image(dest_url.clone()) {
                Some(src) => Event::Start(Tag::Image { link_type, dest_url: src.into(), title, id }),
                None => {
                    note_embed = true;
                    Event::Start(Tag::Link { dest_url: format!("wiki:{dest_url}").into(), link_type, title, id })
                }
            },
            Event::End(TagEnd::Image) if note_embed => {
                note_embed = false;
                Event::End(TagEnd::Link)
            }
            e => e,
        })
    });
    let mut out = String::with_capacity(text.len() * 3 / 2);
    html::push_html(&mut out, events);
    out
}

// ---------- commands called from the UI ----------

fn vault(state: &State<Vault>) -> Res<(PathBuf, PathBuf)> {
    state.0.lock().unwrap().as_ref().map(|o| (o.root.clone(), o.db.clone())).ok_or_else(|| "No vault open".into())
}

/// First column of every row.
fn col<T: rusqlite::types::FromSql>(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Res<Vec<T>> {
    let mut stmt = c.prepare(sql).map_err(err)?;
    let rows = stmt.query_map(p, |r| r.get(0)).map_err(err)?;
    rows.collect::<Result<_, _>>().map_err(err)
}

fn file_mtime(p: &Path) -> Res<(i64, i64)> {
    let m = fs::metadata(p).map_err(err)?;
    Ok((mtime(&m), m.len() as i64))
}

/// Native folder picker. async so it runs off the main thread (blocking there would freeze the dialog).
#[tauri::command]
async fn pick_vault(app: AppHandle) -> Option<String> {
    app.dialog().file().blocking_pick_folder().and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned())
}

/// A vault folder, and optionally a note in it, given on the command line:
/// `obsidian-lite ~/Notes` or `obsidian-lite ~/Notes "Projects/Plan.md"`.
#[tauri::command]
fn startup_vault() -> Option<(String, Option<String>)> {
    let mut args = std::env::args().skip(1);
    let vault = args.next().filter(|a| Path::new(a).is_dir())?;
    Some((vault, args.next()))
}

/// Open a vault: return its note list right away; indexing and watching run in the background
/// and emit "indexed" each time they finish, so the UI never waits on them.
#[tauri::command]
fn open_vault(app: AppHandle, state: State<Vault>, root: String) -> Res<Opened> {
    let root = fs::canonicalize(&root).map_err(err)?;
    if !root.is_dir() {
        return Err(format!("Not a folder: {}", root.display()));
    }
    // One index file per vault, kept in the app's data folder so the vault itself stays clean.
    // (DefaultHasher can change between Rust versions; worst case is one fresh re-index.)
    let mut h = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut h);
    let dir = app.path().app_data_dir().map_err(err)?;
    fs::create_dir_all(&dir).map_err(err)?;
    let db_path = dir.join(format!("index-{:016x}.db", h.finish()));
    app.asset_protocol_scope().allow_directory(&root, true).map_err(err)?; // images in reading mode

    let (send, recv) = mpsc::channel();
    let old = state.0.lock().unwrap().replace(Open { root: root.clone(), db: db_path.clone(), watcher: send.clone() });
    if let Some(old) = old {
        let _ = old.watcher.send(Msg::Stop);
    }
    let (files, _, empty_dirs) = scan(&root);
    let opened = Opened { root: root.to_string_lossy().into_owned(), files: files.into_iter().map(|f| f.0).collect(), empty_dirs };
    thread::spawn(move || watch_vault(app, root, db_path, send, recv));
    Ok(opened)
}

#[tauri::command]
fn read_note(state: State<Vault>, path: String) -> Res<String> {
    let (root, _) = vault(&state)?;
    fs::read_to_string(resolve(&root, &path)?).map_err(err)
}

/// Save a note, then update just that note's index rows.
#[tauri::command]
fn write_note(state: State<Vault>, path: String, text: String) -> Res<()> {
    let (root, db_path) = vault(&state)?;
    let full = resolve(&root, &path)?;
    fs::write(&full, &text).map_err(err)?;
    let (m, s) = file_mtime(&full)?;
    index_note(&db(&db_path).map_err(err)?, &path, m, s, &text).map_err(err)
}

/// Create an empty note (and its folders). Fails if it already exists, so nothing is overwritten.
#[tauri::command]
fn create_note(state: State<Vault>, path: String) -> Res<()> {
    let (root, db_path) = vault(&state)?;
    let full = resolve(&root, &path)?;
    fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
    fs::OpenOptions::new().write(true).create_new(true).open(&full).map_err(|e| format!("{path}: {e}"))?;
    let (m, s) = file_mtime(&full)?;
    index_note(&db(&db_path).map_err(err)?, &path, m, s, "").map_err(err)
}

/// Create a folder (and any missing parents) in the vault.
#[tauri::command]
fn create_folder(state: State<Vault>, path: String) -> Res<()> {
    let (root, _) = vault(&state)?;
    fs::create_dir_all(resolve_dir(&root, &path)?).map_err(err)
}

/// Rename or move a note. If its name changed, [[links]] to it in other notes are updated too
/// (skipped when another note has the old name, since those links may mean that one).
/// Returns the notes whose text was rewritten.
#[tauri::command]
fn rename_note(state: State<Vault>, from: String, to: String) -> Res<Vec<String>> {
    let (root, db_path) = vault(&state)?;
    let (src, dst) = (resolve(&root, &from)?, resolve(&root, &to)?);
    if from == to {
        return Ok(vec![]);
    }
    // Refuse to overwrite another note (a case-only rename of the same file is fine).
    if dst.exists() && fs::canonicalize(&dst).ok() != fs::canonicalize(&src).ok() {
        return Err(format!("{to} already exists"));
    }
    fs::create_dir_all(dst.parent().unwrap()).map_err(err)?;
    fs::rename(&src, &dst).map_err(err)?;

    let c = db(&db_path).map_err(err)?;
    remove_note(&c, &from).map_err(err)?;
    let text = fs::read_to_string(&dst).map_err(err)?;
    let (m, s) = file_mtime(&dst)?;
    index_note(&c, &to, m, s, &text).map_err(err)?;

    let (old, new) = (stem(&from), Path::new(&to).file_stem().unwrap().to_string_lossy().into_owned());
    let mut rewritten = vec![];
    let same_name_left = col::<String>(&c, "SELECT path FROM notes", [])?.iter().any(|p| stem(p) == old);
    if old == new.to_lowercase() || same_name_left {
        return Ok(rewritten);
    }
    let sources: Vec<String> = col(&c, "SELECT DISTINCT src FROM links WHERE dst = ?1", [&old])?;
    for rel in sources {
        let full = resolve(&root, &rel)?;
        let Ok(text) = fs::read_to_string(&full) else { continue };
        if let Some(text) = relink(&text, &old, &new) {
            fs::write(&full, &text).map_err(err)?;
            let (m, s) = file_mtime(&full)?;
            index_note(&c, &rel, m, s, &text).map_err(err)?;
            rewritten.push(rel);
        }
    }
    Ok(rewritten)
}

/// Delete = move into the vault's .trash folder (like Obsidian), so it can be recovered.
#[tauri::command]
fn delete_note(state: State<Vault>, path: String) -> Res<()> {
    let (root, db_path) = vault(&state)?;
    let full = resolve(&root, &path)?;
    let trash = root.join(".trash");
    fs::create_dir_all(&trash).map_err(err)?;
    let name = full.file_stem().unwrap().to_string_lossy().into_owned();
    let mut dst = trash.join(format!("{name}.md"));
    for n in 1.. {
        if !dst.exists() {
            break;
        }
        dst = trash.join(format!("{name} {n}.md"));
    }
    fs::rename(&full, &dst).map_err(err)?;
    remove_note(&db(&db_path).map_err(err)?, &path).map_err(err)
}

/// Full-text search over note titles and bodies (each word matches as a prefix).
/// A query starting with # searches tags instead: "#proj" finds #project and #project/x.
#[tauri::command]
fn search(state: State<Vault>, q: String) -> Res<Vec<Hit>> {
    let (_, db_path) = vault(&state)?;
    let c = db(&db_path).map_err(err)?;
    let q = q.trim();
    if let Some(tag) = q.strip_prefix('#') {
        let mut stmt = c
            .prepare("SELECT src, group_concat('#' || tag, ' ') FROM tags WHERE tag LIKE ?1 || '%' GROUP BY src ORDER BY src LIMIT 200")
            .map_err(err)?;
        let hits = stmt.query_map([tag.to_lowercase()], |r| Ok(Hit { path: r.get(0)?, snippet: r.get(1)? })).map_err(err)?;
        return hits.collect::<Result<_, _>>().map_err(err);
    }
    // Quote every word so characters like - : * in the query can't break FTS syntax.
    let query: Vec<String> = q.split_whitespace().map(|w| format!("\"{}\"*", w.replace('"', "\"\""))).collect();
    if query.is_empty() {
        return Ok(vec![]);
    }
    let mut stmt = c
        .prepare(
            "SELECT n.path, snippet(fts, 1, '', '', '…', 12) FROM fts
             JOIN notes n ON n.id = fts.rowid WHERE fts MATCH ?1 ORDER BY rank LIMIT 50",
        )
        .map_err(err)?;
    let hits = stmt.query_map([query.join(" ")], |r| Ok(Hit { path: r.get(0)?, snippet: r.get(1)? })).map_err(err)?;
    hits.collect::<Result<_, _>>().map_err(err)
}

/// Notes that link to `path`: one indexed lookup instead of scanning the vault.
#[tauri::command]
fn backlinks(state: State<Vault>, path: String) -> Res<Vec<String>> {
    let (_, db_path) = vault(&state)?;
    let c = db(&db_path).map_err(err)?;
    col(&c, "SELECT DISTINCT src FROM links WHERE dst = ?1 AND src <> ?2 ORDER BY src", params![stem(&path), path])
}

/// Notes that mention this note's name without linking to it. Uses the search index,
/// and only runs when the user opens the "Unlinked mentions" section.
#[tauri::command]
fn unlinked(state: State<Vault>, path: String) -> Res<Vec<Hit>> {
    let (_, db_path) = vault(&state)?;
    let c = db(&db_path).map_err(err)?;
    let title = Path::new(&path).file_stem().map(|s| s.to_string_lossy().replace('"', "\"\"")).unwrap_or_default();
    let mut stmt = c
        .prepare(
            "SELECT n.path, snippet(fts, 1, '', '', '…', 12) FROM fts JOIN notes n ON n.id = fts.rowid
             WHERE fts MATCH ?1 AND n.path <> ?2 AND n.path NOT IN (SELECT src FROM links WHERE dst = ?3)
             ORDER BY rank LIMIT 50",
        )
        .map_err(err)?;
    let hits = stmt
        .query_map(params![format!("body : \"{title}\""), path, stem(&path)], |r| Ok(Hit { path: r.get(0)?, snippet: r.get(1)? }))
        .map_err(err)?;
    hits.collect::<Result<_, _>>().map_err(err)
}

/// Every note and every link between notes, for the graph view. Built only when it's opened.
#[tauri::command]
fn graph(state: State<Vault>) -> Res<Graph> {
    let (_, db_path) = vault(&state)?;
    let c = db(&db_path).map_err(err)?;
    let nodes: Vec<String> = col(&c, "SELECT path FROM notes ORDER BY path", [])?;
    let index: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
    let mut by_name = HashMap::new();
    for (i, p) in nodes.iter().enumerate() {
        by_name.entry(stem(p)).or_insert(i);
    }
    let mut stmt = c.prepare("SELECT src, dst FROM links").map_err(err)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(err)?;
    let links: Vec<(String, String)> = rows.collect::<Result<_, _>>().map_err(err)?;
    let mut edges: Vec<(usize, usize)> = links
        .iter()
        .filter_map(|(s, d)| Some((*index.get(s.as_str())?, *by_name.get(d)?)))
        .filter(|(a, b)| a != b)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    edges.sort();
    Ok(Graph { nodes, edges })
}

/// HTML for reading mode (see `render`).
#[tauri::command]
fn render_note(state: State<Vault>, text: String) -> Res<String> {
    let (root, _) = vault(&state)?;
    Ok(render(&root, &text))
}

/// Open a web or mail link in the system's default app.
#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Res<()> {
    if !["http://", "https://", "mailto:"].iter().any(|p| url.starts_with(p)) {
        return Err(format!("Not opening {url}"));
    }
    app.opener().open_url(url, None::<&str>).map_err(err)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Vault::default())
        .invoke_handler(tauri::generate_handler![
            pick_vault,
            startup_vault,
            open_vault,
            read_note,
            write_note,
            create_note,
            create_folder,
            rename_note,
            delete_note,
            search,
            backlinks,
            unlinked,
            graph,
            render_note,
            open_url
        ])
        .run(tauri::generate_context!())
        .expect("error while running Obsidian Lite");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_parse() {
        assert_eq!(links("see [[Foo]] and [[dir/Bar Baz|alias]], [[Qux#Head]] [[]] [[open"), ["foo", "bar baz", "qux"]);
    }

    #[test]
    fn relink_keeps_alias_and_heading() {
        let text = "[[Old]] [[dir/old#H|shown]] [[Other]] [[Old";
        assert_eq!(relink(text, "old", "New").unwrap(), "[[New]] [[New#H|shown]] [[Other]] [[Old");
        assert_eq!(relink("[[Other]]", "old", "New"), None);
    }

    #[test]
    fn tags_parse() {
        let text = "---\ntags: [Alpha, \"beta\"]\naliases:\n  - x\n---\n# Heading\n#gamma and #nested/tag, not a#b or #123 or ##\n```\n#include\n```\n#Gamma";
        assert_eq!(tags(text), ["alpha", "beta", "gamma", "nested/tag"]);
        assert_eq!(tags("---\ntags:\n  - one\n  - two\ntitle: x\n---\nbody"), ["one", "two"]);
    }

    #[test]
    fn resolve_stays_in_vault() {
        let root = Path::new("/vault");
        assert_eq!(resolve(root, "a/b.md").unwrap(), Path::new("/vault/a/b.md"));
        assert!(resolve(root, "../x.md").is_err());
        assert!(resolve(root, "/etc/x.md").is_err());
        assert!(resolve(root, "a/b.txt").is_err());
        assert_eq!(resolve_dir(root, "a/b").unwrap(), Path::new("/vault/a/b"));
        for bad in ["", "../x", "/etc", "a/.git", "node_modules"] {
            assert!(resolve_dir(root, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn render_is_safe_and_routes_links() {
        let root = std::env::temp_dir();
        let html = render(&root, "[[Note|alias]] [x](javascript:alert(1)) [w](https://a.b) <script>bad()</script> ![[Other]]");
        assert!(html.contains(r#"<a href="wiki:Note">alias</a>"#), "{html}");
        assert!(html.contains(r##"<a href="#">x</a>"##), "{html}");
        assert!(html.contains(r#"href="https://a.b""#), "{html}");
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains(r#"<a href="wiki:Other">"#), "{html}");
        assert!(!render(&root, "---\nsecret: 1\n---\nbody").contains("secret"));
    }

    #[test]
    fn youtube_embeds() {
        for url in ["https://www.youtube.com/watch?v=jNQXAC9IVRw&t=5", "https://youtu.be/jNQXAC9IVRw?si=x", "https://youtube.com/shorts/jNQXAC9IVRw"] {
            assert_eq!(youtube_id(url), Some("jNQXAC9IVRw"), "{url}");
        }
        assert_eq!(youtube_id("https://youtu.be/a\"onload=x"), None);
        assert_eq!(youtube_id("https://example.com/watch?v=abc"), None);
        let html = render(&std::env::temp_dir(), "![clip](https://youtu.be/jNQXAC9IVRw) [link](https://youtu.be/jNQXAC9IVRw)");
        assert!(html.contains(r#"<a class="video" href="https://www.youtube.com/watch?v=jNQXAC9IVRw""#), "{html}");
        assert!(html.contains(r#"src="https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg""#), "{html}");
        assert!(!html.contains("clip"), "alt text dropped: {html}");
        assert!(html.contains(r#"<a href="https://youtu.be/jNQXAC9IVRw">link</a>"#), "plain links stay links: {html}");
    }

    #[test]
    fn index_search_backlinks() {
        let dir = std::env::temp_dir().join(format!("obsidian-lite-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join("Home.md"), "Welcome. See [[Ideas]]. #start").unwrap();
        fs::write(dir.join("sub/Ideas.md"), "A rocket idea, linked from nowhere else.").unwrap();
        fs::write(dir.join("Plain.md"), "These ideas are not linked.").unwrap();
        fs::write(dir.join(".git/skip.md"), "[[Ideas]]").unwrap();
        fs::create_dir_all(dir.join("new/inner")).unwrap();
        fs::create_dir_all(dir.join("hidden-only")).unwrap();
        fs::write(dir.join("hidden-only/.DS_Store"), "").unwrap();
        let db_path = dir.join("index.db");

        let (files, _, empty) = scan(&dir);
        assert_eq!(empty, ["hidden-only", "new/inner"], "only folders with nothing visible in them");
        assert_eq!(files.len(), 3, ".git is skipped");
        assert_eq!(index_all(&dir, &db_path, &files).unwrap().len(), 3);
        assert!(index_all(&dir, &db_path, &files).unwrap().is_empty(), "unchanged files are not re-read");

        let c = db(&db_path).unwrap();
        let one = |sql: &str| -> String { c.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(one("SELECT src FROM links WHERE dst = 'ideas'"), "Home.md");
        assert_eq!(one("SELECT src FROM tags WHERE tag = 'start'"), "Home.md");
        assert_eq!(one("SELECT n.path FROM fts JOIN notes n ON n.id = fts.rowid WHERE fts MATCH '\"rock\"*'"), "sub/Ideas.md");
        // unlinked mentions: Plain.md says "ideas" without linking, Home.md links so it's excluded
        assert_eq!(
            one("SELECT n.path FROM fts JOIN notes n ON n.id = fts.rowid WHERE fts MATCH 'body : \"Ideas\"'
                 AND n.path <> 'sub/Ideas.md' AND n.path NOT IN (SELECT src FROM links WHERE dst = 'ideas')"),
            "Plain.md"
        );

        fs::remove_file(dir.join("Home.md")).unwrap();
        index_all(&dir, &db_path, &scan(&dir).0).unwrap();
        let n: i64 = c.query_row("SELECT count(*) FROM links", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "deleted notes drop their links");
        assert_eq!(find_file(&dir, "Ideas.md"), Some(dir.join("sub/Ideas.md")));
        fs::remove_dir_all(&dir).unwrap();
    }
}
