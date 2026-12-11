// Obsidian Lite backend: list notes, read/write them, and keep a SQLite index
// (full-text search + links) so nothing has to be held in RAM or rescanned.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use std::{fs, thread};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

/// The open vault: (root folder, index database file).
#[derive(Default)]
struct Vault(Mutex<Option<(PathBuf, PathBuf)>>);

#[derive(Serialize)]
struct Hit {
    path: String,
    snippet: String,
}

#[derive(Serialize, Clone)]
struct Indexed {
    total: usize,
    changed: usize,
}

type Res<T> = Result<T, String>;
fn err(e: impl ToString) -> String {
    e.to_string()
}

// ---------- index ----------

fn db(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    c.busy_timeout(std::time::Duration::from_secs(5))?; // a save can wait while the indexer writes
    c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
    c.pragma_update(None, "synchronous", "NORMAL")?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS notes(id INTEGER PRIMARY KEY, path TEXT UNIQUE, mtime INTEGER, size INTEGER);
         CREATE TABLE IF NOT EXISTS links(src TEXT, dst TEXT);
         CREATE INDEX IF NOT EXISTS links_src ON links(src);
         CREATE INDEX IF NOT EXISTS links_dst ON links(dst);
         CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(title, body);",
    )?;
    Ok(c)
}

/// All .md files under `dir` as (relative path, mtime ms, size). Skips dot-folders
/// (.git, .obsidian, .trash) and node_modules; doesn't follow symlinked folders.
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, i64, i64)>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !name.starts_with('.') && name != "node_modules" {
                walk(root, &e.path(), out);
            }
        } else if name.ends_with(".md") {
            let Ok(m) = e.metadata() else { continue };
            let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
            let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel, mtime, m.len() as i64));
        }
    }
}

/// Lower-cased note names this text links to: [[Note]], [[folder/Note|alias]], [[Note#heading]].
fn links(text: &str) -> Vec<String> {
    text.split("[[")
        .skip(1)
        .filter_map(|s| {
            let inner = &s[..s.find("]]")?];
            let target = inner.split(['|', '#']).next()?.trim();
            let name = target.rsplit('/').next()?.trim_end_matches(".md");
            (!name.is_empty()).then(|| name.to_lowercase())
        })
        .collect()
}

/// A note's link name: "folder/My Note.md" -> "my note" (Obsidian links by file name).
fn stem(rel: &str) -> String {
    Path::new(rel).file_stem().map_or(String::new(), |s| s.to_string_lossy().to_lowercase())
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
    Ok(())
}

fn remove_note(c: &Connection, rel: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM fts WHERE rowid = (SELECT id FROM notes WHERE path = ?1)", [rel])?;
    c.execute("DELETE FROM notes WHERE path = ?1", [rel])?;
    c.execute("DELETE FROM links WHERE src = ?1", [rel])?;
    Ok(())
}

/// Bring the index in line with the disk. Only files whose mtime/size changed are read,
/// so reopening a vault is nearly free. Returns (notes on disk, notes re-indexed).
// ponytail: one thread reads files one by one; read in parallel if first index of huge vaults is slow
fn index_all(root: &Path, db_path: &Path) -> rusqlite::Result<(usize, usize)> {
    let mut files = vec![];
    walk(root, root, &mut files);
    let mut c = db(db_path)?;
    let tx = c.transaction()?;
    let known: HashMap<String, (i64, i64)> = tx
        .prepare("SELECT path, mtime, size FROM notes")?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<Result<_, _>>()?;
    let mut changed = 0;
    for (rel, mtime, size) in &files {
        if known.get(rel) == Some(&(*mtime, *size)) {
            continue;
        }
        let Ok(text) = fs::read_to_string(root.join(rel)) else { continue };
        index_note(&tx, rel, *mtime, *size, &text)?;
        changed += 1;
    }
    let on_disk: HashSet<&str> = files.iter().map(|f| f.0.as_str()).collect();
    for rel in known.keys().filter(|p| !on_disk.contains(p.as_str())) {
        remove_note(&tx, rel)?;
    }
    tx.commit()?;
    Ok((files.len(), changed))
}

/// Turn a vault-relative path from the UI into a real path, refusing anything that escapes the vault.
fn resolve(root: &Path, rel: &str) -> Res<PathBuf> {
    let p = Path::new(rel);
    if !rel.ends_with(".md") || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("Not a note path: {rel}"));
    }
    Ok(root.join(p))
}

// ---------- commands called from the UI ----------

fn vault(state: &State<Vault>) -> Res<(PathBuf, PathBuf)> {
    state.0.lock().unwrap().clone().ok_or_else(|| "No vault open".into())
}

/// Native folder picker. async so it runs off the main thread (blocking there would freeze the dialog).
#[tauri::command]
async fn pick_vault(app: AppHandle) -> Option<String> {
    app.dialog().file().blocking_pick_folder().and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned())
}

/// Open a vault: return its note list right away, then index in the background
/// and emit "indexed" when done, so the UI never waits on indexing.
#[tauri::command]
fn open_vault(app: AppHandle, state: State<Vault>, root: String) -> Res<Vec<String>> {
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
    *state.0.lock().unwrap() = Some((root.clone(), db_path.clone()));

    let mut files = vec![];
    walk(&root, &root, &mut files);
    let mut paths: Vec<String> = files.into_iter().map(|f| f.0).collect();
    paths.sort();

    thread::spawn(move || match index_all(&root, &db_path) {
        Ok((total, changed)) => drop(app.emit("indexed", Indexed { total, changed })),
        Err(e) => eprintln!("indexing failed: {e}"),
    });
    Ok(paths)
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
    let m = fs::metadata(&full).map_err(err)?;
    let mtime = m.modified().map_err(err)?.duration_since(UNIX_EPOCH).map_err(err)?.as_millis() as i64;
    index_note(&db(&db_path).map_err(err)?, &path, mtime, m.len() as i64, &text).map_err(err)
}

/// Full-text search over note titles and bodies. Each word is matched as a prefix.
#[tauri::command]
fn search(state: State<Vault>, q: String) -> Res<Vec<Hit>> {
    let (_, db_path) = vault(&state)?;
    // Quote every word so characters like - : * in the query can't break FTS syntax.
    let query: Vec<String> = q.split_whitespace().map(|w| format!("\"{}\"*", w.replace('"', "\"\""))).collect();
    if query.is_empty() {
        return Ok(vec![]);
    }
    let c = db(&db_path).map_err(err)?;
    let mut stmt = c
        .prepare(
            "SELECT n.path, snippet(fts, 1, '', '', '…', 12) FROM fts
             JOIN notes n ON n.id = fts.rowid WHERE fts MATCH ?1 ORDER BY rank LIMIT 50",
        )
        .map_err(err)?;
    let hits = stmt
        .query_map([query.join(" ")], |r| Ok(Hit { path: r.get(0)?, snippet: r.get(1)? }))
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;
    Ok(hits)
}

/// Notes that link to `path`: one indexed lookup instead of scanning the vault.
#[tauri::command]
fn backlinks(state: State<Vault>, path: String) -> Res<Vec<String>> {
    let (_, db_path) = vault(&state)?;
    let c = db(&db_path).map_err(err)?;
    let mut stmt = c.prepare("SELECT DISTINCT src FROM links WHERE dst = ?1 AND src <> ?2 ORDER BY src").map_err(err)?;
    let rows = stmt.query_map(params![stem(&path), path], |r| r.get(0)).map_err(err)?.collect::<Result<_, _>>().map_err(err)?;
    Ok(rows)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Vault::default())
        .invoke_handler(tauri::generate_handler![pick_vault, open_vault, read_note, write_note, search, backlinks])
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
    fn resolve_stays_in_vault() {
        let root = Path::new("/vault");
        assert_eq!(resolve(root, "a/b.md").unwrap(), Path::new("/vault/a/b.md"));
        assert!(resolve(root, "../x.md").is_err());
        assert!(resolve(root, "/etc/x.md").is_err());
        assert!(resolve(root, "a/b.txt").is_err());
    }

    #[test]
    fn index_search_backlinks() {
        let dir = std::env::temp_dir().join(format!("obsidian-lite-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join("Home.md"), "Welcome. See [[Ideas]].").unwrap();
        fs::write(dir.join("sub/Ideas.md"), "A rocket idea, linked from nowhere else.").unwrap();
        fs::write(dir.join(".git/skip.md"), "[[Ideas]]").unwrap();
        let db_path = dir.join("index.db");

        assert_eq!(index_all(&dir, &db_path).unwrap(), (2, 2));
        assert_eq!(index_all(&dir, &db_path).unwrap(), (2, 0), "unchanged files are not re-read");

        let c = db(&db_path).unwrap();
        let src: String = c.query_row("SELECT src FROM links WHERE dst = 'ideas'", [], |r| r.get(0)).unwrap();
        assert_eq!(src, "Home.md");
        let hit: String = c
            .query_row("SELECT n.path FROM fts JOIN notes n ON n.id = fts.rowid WHERE fts MATCH '\"rock\"*'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hit, "sub/Ideas.md");

        fs::remove_file(dir.join("Home.md")).unwrap();
        assert_eq!(index_all(&dir, &db_path).unwrap(), (1, 0));
        let n: i64 = c.query_row("SELECT count(*) FROM links", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "deleted notes drop their links");
        fs::remove_dir_all(&dir).unwrap();
    }
}
