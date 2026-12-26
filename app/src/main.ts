import "./style.css";
import { invoke, convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Menu } from "@tauri-apps/api/menu";
import { EditorView, keymap, Decoration, MatchDecorator, ViewPlugin, type DecorationSet, type ViewUpdate } from "@codemirror/view";
import { EditorState } from "@codemirror/state";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { markdown } from "@codemirror/lang-markdown";
import { syntaxHighlighting, HighlightStyle } from "@codemirror/language";
import { yamlFrontmatter } from "@codemirror/lang-yaml";
import { tags as t } from "@lezer/highlight";
import { showGraph, type GraphData } from "./graph";

type Tree = { [name: string]: Tree | string }; // string = a note's path
type Hit = { path: string; snippet: string };
type Indexed = { root: string; files: string[]; empty_dirs: string[]; changed: string[] };

const $ = <T extends HTMLElement = HTMLElement>(sel: string) => document.querySelector<T>(sel)!;
const el = <K extends keyof HTMLElementTagNameMap>(tag: K) => document.createElement(tag);
const status = (msg: string) => ($("#status").textContent = msg);
const nameOf = (path: string) => path.replace(/\.md$/i, "");
const stemOf = (path: string) => nameOf(path.split("/").pop()!);
const dirOf = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf("/")));
const searching = () => $<HTMLInputElement>("#q").value.trim() !== "";
const vaultOpen = () => vaultRoot || (status("Open a vault first"), false);

let vaultRoot = "";
let files: string[] = [];
let emptyDirs: string[] = []; // folders with nothing in them yet, still shown in the tree
let current: string | null = null;
let reading = false;
let loading = false; // true while the app itself replaces the editor text (not a user edit)
let pending: (() => Promise<void>) | null = null; // unsaved edit, written after a short pause
let saveTimer = 0;
const openFolders = new Set<string>();

// ---------- editor ----------
const LINK = /\[\[([^\]\n]+)\]\]/g;
const linkDecorator = new MatchDecorator({
  regexp: LINK,
  decoration: Decoration.mark({ class: "cm-wikilink", attributes: { title: "Ctrl+click to open" } }),
});
const wikiLinks = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = linkDecorator.createDeco(view);
    }
    update(u: ViewUpdate) {
      this.decorations = linkDecorator.updateDeco(u, this.decorations);
    }
  },
  { decorations: (v) => v.decorations },
);

// Ctrl/Cmd+click on a [[link]] opens it.
const linkClicks = EditorView.domEventHandlers({
  mousedown(e, view) {
    if (!(e.ctrlKey || e.metaKey)) return false;
    const pos = view.posAtCoords({ x: e.clientX, y: e.clientY });
    if (pos == null) return false;
    const line = view.state.doc.lineAt(pos);
    for (const m of line.text.matchAll(LINK)) {
      const from = line.from + m.index!;
      if (pos >= from && pos <= from + m[0].length) {
        e.preventDefault();
        openLink(m[1]);
        return true;
      }
    }
    return false;
  },
});

// Markdown look: sized headings, dimmed markup characters (# ** > -), no underlines.
const noteStyle = HighlightStyle.define([
  { tag: t.heading1, fontSize: "1.6em", fontWeight: "700" },
  { tag: t.heading2, fontSize: "1.35em", fontWeight: "700" },
  { tag: t.heading3, fontSize: "1.15em", fontWeight: "700" },
  { tag: [t.heading4, t.heading5, t.heading6], fontWeight: "700" },
  { tag: t.strong, fontWeight: "700" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.strikethrough, textDecoration: "line-through" },
  { tag: [t.link, t.url], color: "var(--accent)" },
  { tag: t.monospace, fontFamily: "ui-monospace, monospace", backgroundColor: "var(--bg2)" },
  { tag: t.quote, color: "var(--muted)", fontStyle: "italic" },
  { tag: [t.processingInstruction, t.meta, t.contentSeparator, t.propertyName, t.definition(t.propertyName)], color: "var(--muted)" },
]);

const editor = new EditorView({ parent: $("#editor") });

function editorState(doc: string) {
  return EditorState.create({
    doc,
    extensions: [
      history(),
      keymap.of([...defaultKeymap, ...historyKeymap]),
      yamlFrontmatter({ content: markdown() }),
      syntaxHighlighting(noteStyle),
      EditorView.lineWrapping,
      wikiLinks,
      linkClicks,
      EditorView.updateListener.of((u) => u.docChanged && !loading && current && queueSave(current, u.state.doc.toString())),
    ],
  });
}

function queueSave(path: string, text: string) {
  clearTimeout(saveTimer);
  pending = () => invoke("write_note", { path, text });
  saveTimer = window.setTimeout(flush, 400);
}

async function flush() {
  clearTimeout(saveTimer);
  const save = pending;
  pending = null;
  await save?.().catch((e) => status(`Save failed: ${e}`));
}

// ---------- opening, creating, renaming, deleting ----------
async function openNote(path: string) {
  await flush();
  const text = await invoke<string>("read_note", { path }).catch((e) => (status(String(e)), null));
  if (text === null) return;
  current = path;
  localStorage.lastNote = path;
  editor.setState(editorState(text)); // fresh undo history per note
  $("#bar").hidden = false;
  $<HTMLInputElement>("#title").value = nameOf(path);
  reveal(dirOf(path));
  // re-render the tree only if the note's folder isn't showing yet (keeps the scroll position)
  if (searching() || document.querySelector(`#list a[data-path="${CSS.escape(path)}"]`)) markActive();
  else showTree();
  if (reading) await renderPreview();
  else showEditor(), editor.focus();
  showBacklinks();
}

function closeNote() {
  current = null;
  pending = null;
  editor.setState(editorState(""));
  $("#bar").hidden = true;
  $("#editor").hidden = true;
  $("#preview").hidden = false;
  $("#preview").innerHTML = `<p style="color:var(--muted)">${vaultRoot ? "Pick a note, press Ctrl+O to find one, or Ctrl+N for a new one." : "Open a vault (a folder of .md files) to start."}</p>`;
  showBacklinks();
}

/// Open a [[link]] target. Like Obsidian: match by file name anywhere, prefer an exact path,
/// and create the note if it doesn't exist yet.
async function openLink(target: string) {
  const t = target.split(/[|#]/)[0].trim().replace(/\.md$/i, "");
  if (!t) return;
  const lower = t.toLowerCase();
  const name = lower.split("/").pop()!;
  const exact = files.find((p) => p.toLowerCase() === lower + ".md");
  const byName = files.filter((p) => stemOf(p).toLowerCase() === name).sort((a, b) => a.length - b.length)[0];
  const path = exact ?? byName;
  if (path) return openNote(path);
  await createNote(t + ".md");
}

async function createNote(path: string) {
  if (!vaultOpen()) return;
  await flush();
  try {
    await invoke("create_note", { path });
  } catch (e) {
    return status(String(e));
  }
  files = [...files, path].sort();
  await openNote(path);
}

async function newNote(dir = "") {
  if (!vaultOpen()) return;
  const prefix = dir && dir + "/";
  const taken = new Set(files.map((p) => p.toLowerCase()));
  let name = prefix + "Untitled";
  for (let i = 1; taken.has(name.toLowerCase() + ".md"); i++) name = `${prefix}Untitled ${i}`;
  await createNote(name + ".md");
  const title = $<HTMLInputElement>("#title");
  title.focus();
  title.setSelectionRange(prefix.length, title.value.length); // typing replaces the name, keeps the folder
}

async function newFolder(dir = "") {
  if (!vaultOpen()) return;
  const name = await ask(dir ? `New folder in ${dir}` : "New folder");
  if (!name) return;
  const path = (dir && dir + "/") + name.replace(/^\/+|\/+$/g, "");
  try {
    await invoke("create_folder", { path });
  } catch (e) {
    return status(String(e));
  }
  if (!emptyDirs.includes(path)) emptyDirs = [...emptyDirs, path];
  reveal(path);
  showTree();
}

/// Ask for a name in a small dialog; null if cancelled.
function ask(label: string): Promise<string | null> {
  const d = $<HTMLDialogElement>("#ask");
  const input = d.querySelector("input")!;
  d.querySelector("span")!.textContent = label;
  input.value = "";
  d.returnValue = "";
  d.showModal();
  return new Promise((done) => d.addEventListener("close", () => done(d.returnValue === "ok" ? input.value.trim() : null), { once: true }));
}

const title = $<HTMLInputElement>("#title");
title.addEventListener("keydown", (e) => {
  if (e.key === "Enter") title.blur();
  if (e.key === "Escape") (title.value = nameOf(current ?? "")), title.blur();
});
title.addEventListener("change", async () => {
  if (!current) return;
  const to = title.value.trim().replace(/\.md$/i, "") + ".md";
  if (to === ".md" || to === current) return void (title.value = nameOf(current));
  await flush();
  try {
    const rewritten = await invoke<string[]>("rename_note", { from: current, to });
    files = files.map((p) => (p === current ? to : p)).sort();
    current = to;
    localStorage.lastNote = to;
    title.value = nameOf(to);
    refreshList();
    showBacklinks();
    status(rewritten.length ? `Renamed · links updated in ${rewritten.length} note(s)` : "Renamed");
  } catch (e) {
    status(String(e));
    title.value = nameOf(current);
  }
});

// Delete needs a second click within 3 s, then moves the note to the vault's .trash folder.
const del = $("#del");
let delTimer = 0;
const resetDel = () => (clearTimeout(delTimer), del.classList.remove("confirm"), (del.textContent = "Delete"));
del.addEventListener("click", async () => {
  if (!del.classList.contains("confirm")) {
    del.classList.add("confirm");
    del.textContent = "Really delete?";
    delTimer = window.setTimeout(resetDel, 3000);
    return;
  }
  resetDel();
  if (!current) return;
  await flush();
  const path = current;
  try {
    await invoke("delete_note", { path });
    files = files.filter((p) => p !== path);
    closeNote();
    refreshList();
    status(`Moved ${stemOf(path)} to .trash`);
  } catch (e) {
    status(String(e));
  }
});

// ---------- reading mode ----------
function showEditor() {
  $("#editor").hidden = false;
  $("#preview").hidden = true;
}

async function setReading(on: boolean) {
  if (!current) return;
  reading = on;
  $("#mode").textContent = reading ? "Edit" : "Read";
  if (reading) await renderPreview();
  else showEditor(), editor.focus();
}

async function renderPreview() {
  const html = await invoke<string>("render_note", { text: editor.state.doc.toString() }).catch((e) => (status(String(e)), ""));
  const tpl = el("template"); // parsed inert: nothing loads or runs until we've fixed it up
  tpl.innerHTML = html;
  for (const img of tpl.content.querySelectorAll<HTMLImageElement>('img[src^="embed:"]')) {
    img.src = convertFileSrc(safeDecode(img.getAttribute("src")!.slice(6)));
  }
  $("#editor").hidden = true;
  $("#preview").hidden = false;
  $("#preview").replaceChildren(tpl.content);
}

function safeDecode(s: string) {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

$("#mode").addEventListener("click", () => setReading(!reading));
$("#preview").addEventListener("click", (e) => {
  const a = (e.target as HTMLElement).closest("a");
  if (!a) return;
  e.preventDefault(); // never navigate the app window itself
  const href = a.getAttribute("href") ?? "";
  if (href.startsWith("wiki:")) openLink(safeDecode(href.slice(5)));
  else if (/^(https?:|mailto:)/.test(href)) invoke("open_url", { url: href }).catch((e) => status(String(e)));
  else if (href.startsWith("#")) document.getElementById(href.slice(1))?.scrollIntoView();
});

// ---------- sidebar: file tree + search ----------
function noteLink(path: string, label = stemOf(path)) {
  const a = el("a");
  a.dataset.path = path;
  a.textContent = label;
  a.title = path;
  return a;
}

function hitLink(h: Hit) {
  const a = noteLink(h.path, nameOf(h.path));
  a.classList.add("hit");
  const s = el("small");
  s.textContent = h.snippet;
  a.append(s);
  return a;
}

function buildTree(paths: string[], dirs: string[]): Tree {
  const root: Tree = {};
  for (const d of dirs) {
    let node = root;
    for (const part of d.split("/")) node = (node[part] ??= {}) as Tree;
  }
  for (const p of paths) {
    const parts = p.split("/");
    let node = root;
    for (const dir of parts.slice(0, -1)) node = (node[dir] ??= {}) as Tree;
    node[parts[parts.length - 1]] = p;
  }
  return root;
}

// Folders first, then notes. A folder's contents are only built when it's opened,
// so a big vault with closed folders costs almost nothing to show.
function renderTree(tree: Tree, parent: HTMLElement, prefix = "") {
  const isFile = (v: Tree | string) => (typeof v === "string" ? 1 : 0);
  const entries = Object.entries(tree).sort(([a, x], [b, y]) => isFile(x) - isFile(y) || a.localeCompare(b));
  for (const [name, v] of entries) {
    if (typeof v === "string") {
      parent.append(noteLink(v));
      continue;
    }
    const path = prefix + name;
    const d = el("details");
    const s = el("summary");
    s.textContent = name;
    s.dataset.dir = path;
    d.append(s);
    if (openFolders.has(path)) {
      d.open = true;
      renderTree(v, d, path + "/");
    }
    d.addEventListener("toggle", () => {
      if (!d.open) return void openFolders.delete(path);
      openFolders.add(path);
      if (d.childElementCount === 1) renderTree(v, d, path + "/");
    });
    parent.append(d);
  }
}

function showTree() {
  if (searching()) return; // search results are showing
  const list = $("#list");
  list.replaceChildren();
  renderTree(buildTree(files, emptyDirs), list);
  markActive();
}

/// Open a folder and the folders above it in the tree.
function reveal(dir: string) {
  if (dir) dir.split("/").forEach((_, i, parts) => openFolders.add(parts.slice(0, i + 1).join("/")));
}

// Right-click in the tree: a new note or folder in the folder clicked (or the clicked note's folder).
let menuDir = "";
const treeMenu = Menu.new({
  items: [
    { text: "New note", action: () => newNote(menuDir) },
    { text: "New folder", action: () => newFolder(menuDir) },
  ],
});
$("#list").addEventListener("contextmenu", async (e) => {
  if (!vaultRoot || searching()) return;
  e.preventDefault();
  const t = e.target as HTMLElement;
  menuDir = t.closest<HTMLElement>("summary")?.dataset.dir ?? dirOf(t.closest<HTMLElement>("[data-path]")?.dataset.path ?? "");
  (await treeMenu).popup().catch((e) => status(String(e)));
});

function markActive() {
  document.querySelectorAll("#list a.active").forEach((a) => a.classList.remove("active"));
  if (current) document.querySelector(`#list a[data-path="${CSS.escape(current)}"]`)?.classList.add("active");
}

/// Redraw the sidebar list: search results if there's a query, otherwise the file tree.
async function refreshList() {
  const q = $<HTMLInputElement>("#q").value.trim();
  if (!q) return showTree();
  const hits = await invoke<Hit[]>("search", { q }).catch(() => []);
  $("#list").replaceChildren(...hits.map(hitLink));
  markActive();
  status(hits.length ? `${hits.length} match${hits.length > 1 ? "es" : ""}` : "No matches");
}

let searchTimer = 0;
$("#q").addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = window.setTimeout(refreshList, 150);
});

document.addEventListener("click", (e) => {
  const a = (e.target as HTMLElement).closest<HTMLElement>("[data-path]");
  if (a) openNote(a.dataset.path!);
});

// ---------- backlinks + unlinked mentions ----------
async function showBacklinks() {
  const list = $("#back");
  const paths = current ? await invoke<string[]>("backlinks", { path: current }).catch(() => []) : [];
  list.replaceChildren(
    ...paths.map((p) => {
      const li = el("li");
      li.append(noteLink(p, nameOf(p)));
      return li;
    }),
  );
  if (current && !paths.length) list.innerHTML = `<li style="color:var(--muted)">None</li>`;
  if ($<HTMLDetailsElement>("#unlinked").open) showUnlinked();
}

// Only searched when the section is open: never on every note switch otherwise.
async function showUnlinked() {
  const list = $("#unlinked ul");
  const hits = current ? await invoke<Hit[]>("unlinked", { path: current }).catch(() => []) : [];
  list.replaceChildren(
    ...hits.map((h) => {
      const li = el("li");
      li.append(hitLink(h));
      return li;
    }),
  );
  if (current && !hits.length) list.innerHTML = `<li style="color:var(--muted)">None</li>`;
}
$("#unlinked").addEventListener("toggle", () => $<HTMLDetailsElement>("#unlinked").open && showUnlinked());

// ---------- quick switcher (Ctrl+O) ----------
const sw = $<HTMLDialogElement>("#switcher");
const swInput = sw.querySelector("input")!;
const swList = sw.querySelector("ul")!;
let swItems: string[] = [];
let swSel = 0;

/// Letters of q in order inside s; lower score = closer together = better.
function fuzzy(q: string, s: string) {
  let last = -1, gaps = 0;
  for (const c of q) {
    const j = s.indexOf(c, last + 1);
    if (j < 0) return Infinity;
    gaps += j - last - 1;
    last = j;
  }
  return gaps;
}

function swRender() {
  const q = swInput.value.trim().toLowerCase();
  const scored = files.map((p) => {
    const s = nameOf(p).toLowerCase();
    const i = stemOf(p).toLowerCase().indexOf(q);
    return [p, i >= 0 ? i - 1000 : fuzzy(q, s)] as const; // name contains q: always first
  });
  swItems = scored
    .filter(([, score]) => score < Infinity)
    .sort((a, b) => a[1] - b[1] || a[0].length - b[0].length)
    .slice(0, 50)
    .map(([p]) => p);
  swSel = 0;
  swDraw();
}

function swDraw() {
  swList.replaceChildren(
    ...swItems.map((p, i) => {
      const li = el("li");
      li.textContent = stemOf(p);
      const dir = p.split("/").slice(0, -1).join("/");
      if (dir) li.append(Object.assign(el("small"), { textContent: dir }));
      li.classList.toggle("sel", i === swSel);
      li.onclick = () => swChoose(p);
      return li;
    }),
  );
  if (!swItems.length && swInput.value.trim()) {
    swList.append(Object.assign(el("li"), { textContent: `Enter to create “${swInput.value.trim()}”` }));
  }
  swList.children[swSel]?.scrollIntoView({ block: "nearest" });
}

function swChoose(path: string | null) {
  sw.close();
  if (path) openNote(path);
  else if (swInput.value.trim()) openLink(swInput.value.trim()); // opens, or creates if missing
}

swInput.addEventListener("input", swRender);
swInput.addEventListener("keydown", (e) => {
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    swSel = (swSel + (e.key === "ArrowDown" ? 1 : -1) + swItems.length) % Math.max(swItems.length, 1);
    swDraw();
  } else if (e.key === "Enter") {
    e.preventDefault();
    swChoose(e.shiftKey ? null : swItems[swSel] ?? null);
  }
});

function openSwitcher() {
  if (!vaultOpen()) return;
  swInput.value = "";
  swRender();
  sw.showModal();
}

// ---------- graph, settings, shortcuts ----------
async function openGraph() {
  if (!vaultOpen()) return;
  await flush();
  const g = await invoke<GraphData>("graph").catch((e) => (status(String(e)), null));
  if (g) showGraph($<HTMLDialogElement>("#graph"), g, current, openNote);
}

type Settings = { theme: string; fontSize: number; width: number };
const settings: Settings = { theme: "", fontSize: 15, width: 760 };
try {
  Object.assign(settings, JSON.parse(localStorage.settings ?? "{}"));
} catch {}

function applySettings() {
  const root = document.documentElement;
  if (settings.theme) root.dataset.theme = settings.theme;
  else delete root.dataset.theme;
  root.style.setProperty("--font-size", `${settings.fontSize}px`);
  root.style.setProperty("--width", `${settings.width}px`);
  localStorage.settings = JSON.stringify(settings);
}

const settingsForm = $<HTMLFormElement>("#settings form");
settingsForm.addEventListener("input", (e) => {
  const input = e.target as HTMLInputElement | HTMLSelectElement;
  const key = input.name as keyof Settings;
  (settings as Record<string, unknown>)[key] = key === "theme" ? input.value : Number(input.value) || settings[key];
  applySettings();
});

function openSettings() {
  for (const [k, v] of Object.entries(settings)) (settingsForm.elements.namedItem(k) as HTMLInputElement).value = String(v);
  $<HTMLDialogElement>("#settings").showModal();
}

$("#pick").addEventListener("click", async () => {
  const root = await invoke<string | null>("pick_vault");
  if (root) openVault(root);
});
$("#new").addEventListener("click", () => newNote());
$("#graph-btn").addEventListener("click", openGraph);
$("#settings-btn").addEventListener("click", openSettings);

const shortcuts: Record<string, () => unknown> = {
  o: openSwitcher,
  n: newNote,
  e: () => setReading(!reading),
  g: openGraph,
  ",": openSettings,
};
document.addEventListener("keydown", (e) => {
  if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
  const action = shortcuts[e.key.toLowerCase()];
  if (action) {
    e.preventDefault();
    action();
  }
});

// ---------- vault ----------
let lastIndexed: Indexed | null = null;

async function openVault(root: string) {
  await flush();
  lastIndexed = null;
  let opened: { root: string; files: string[]; empty_dirs: string[] };
  try {
    opened = await invoke("open_vault", { root });
  } catch (e) {
    return status(String(e));
  }
  vaultRoot = opened.root;
  files = opened.files;
  emptyDirs = opened.empty_dirs;
  localStorage.vault = vaultRoot;
  openFolders.clear();
  closeNote();
  refreshList();
  status(`${files.length} notes · indexing…`);
  const early = lastIndexed as Indexed | null; // set by the listener while we awaited
  if (early?.root === vaultRoot) applyIndexed(early); // indexing beat us here
  const last = localStorage.lastNote;
  if (last && files.includes(last)) openNote(last);
}

/// The backend re-indexed (vault opened, or files changed on disk).
async function applyIndexed({ files: fresh, empty_dirs, changed }: Indexed) {
  const listChanged = fresh.join("\n") !== files.join("\n") || empty_dirs.join("\n") !== emptyDirs.join("\n");
  files = fresh;
  emptyDirs = empty_dirs;
  if (listChanged) refreshList();
  status(`${files.length} notes` + (changed.length ? ` · ${changed.length} re-indexed` : ""));
  if (current && !files.includes(current)) return closeNote(), status("The open note was moved or deleted outside the app");
  if (current && changed.includes(current) && !pending) {
    // Edited by another app: load the new text, keeping the cursor roughly in place.
    const text = await invoke<string>("read_note", { path: current }).catch(() => null);
    if (text !== null && text !== editor.state.doc.toString()) {
      loading = true;
      const anchor = Math.min(editor.state.selection.main.head, text.length);
      editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: text }, selection: { anchor } });
      loading = false;
      if (reading) renderPreview();
    }
  }
  showBacklinks();
}

listen<Indexed>("indexed", ({ payload }) => {
  lastIndexed = payload;
  if (payload.root === vaultRoot) applyIndexed(payload);
});

window.addEventListener("beforeunload", () => void flush());

applySettings();
closeNote();
invoke<[string, string | null] | null>("startup_vault").then((arg) => {
  if (arg?.[1]) localStorage.lastNote = arg[1];
  const start = arg?.[0] ?? localStorage.vault;
  if (start) openVault(start);
});
