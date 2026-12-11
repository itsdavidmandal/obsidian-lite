import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { EditorView, keymap } from "@codemirror/view";
import { EditorState } from "@codemirror/state";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { markdown } from "@codemirror/lang-markdown";
import { syntaxHighlighting, defaultHighlightStyle } from "@codemirror/language";

type Tree = { [name: string]: Tree | string }; // string = a note's path
type Hit = { path: string; snippet: string };

const $ = (id: string) => document.getElementById(id)!;
const el = <K extends keyof HTMLElementTagNameMap>(tag: K) => document.createElement(tag);
const status = (msg: string) => ($("status").textContent = msg);

let files: string[] = [];
let current: string | null = null;
let pending: (() => Promise<void>) | null = null; // unsaved edit, written after a short pause
let saveTimer = 0;

// ---------- editor ----------
const editor = new EditorView({ parent: $("editor") });

function editorState(doc: string) {
  return EditorState.create({
    doc,
    extensions: [
      history(),
      keymap.of([...defaultKeymap, ...historyKeymap]),
      markdown(),
      syntaxHighlighting(defaultHighlightStyle),
      EditorView.lineWrapping,
      EditorView.updateListener.of((u) => u.docChanged && queueSave(current!, u.state.doc.toString())),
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

async function openNote(path: string) {
  await flush();
  const text = await invoke<string>("read_note", { path }).catch((e) => (status(String(e)), null));
  if (text === null) return;
  current = path;
  localStorage.lastNote = path;
  editor.setState(editorState(text)); // fresh undo history per note
  editor.focus();
  document.querySelectorAll("#list a.active").forEach((a) => a.classList.remove("active"));
  document.querySelector(`#list a[data-path="${CSS.escape(path)}"]`)?.classList.add("active");
  showBacklinks();
}

async function showBacklinks() {
  const list = $("back");
  list.replaceChildren();
  if (!current) return;
  for (const p of await invoke<string[]>("backlinks", { path: current })) {
    const li = el("li");
    li.append(noteLink(p, p.replace(/\.md$/, "")));
    list.append(li);
  }
}

// ---------- sidebar: file tree + search ----------
function noteLink(path: string, label: string) {
  const a = el("a");
  a.dataset.path = path;
  a.textContent = label;
  a.title = path;
  return a;
}

function buildTree(paths: string[]): Tree {
  const root: Tree = {};
  for (const p of paths) {
    const parts = p.split("/");
    let node = root;
    for (const dir of parts.slice(0, -1)) node = (node[dir] ??= {}) as Tree;
    node[parts[parts.length - 1]] = p;
  }
  return root;
}

// Folders first, then notes, alphabetical. <details> gives collapsing for free.
function renderTree(tree: Tree, parent: HTMLElement) {
  const isFile = (v: Tree | string) => (typeof v === "string" ? 1 : 0);
  const entries = Object.entries(tree).sort(([a, x], [b, y]) => isFile(x) - isFile(y) || a.localeCompare(b));
  for (const [name, v] of entries) {
    if (typeof v === "string") {
      parent.append(noteLink(v, name.replace(/\.md$/, "")));
    } else {
      const d = el("details");
      const s = el("summary");
      s.textContent = name;
      d.append(s);
      renderTree(v, d);
      parent.append(d);
    }
  }
}

function showTree() {
  // ponytail: renders every row; virtualize the list if vaults reach ~20k notes
  const list = $("list");
  list.replaceChildren();
  renderTree(buildTree(files), list);
  if (current) document.querySelector(`#list a[data-path="${CSS.escape(current)}"]`)?.classList.add("active");
}

let searchTimer = 0;
$("q").addEventListener("input", (e) => {
  clearTimeout(searchTimer);
  const q = (e.target as HTMLInputElement).value.trim();
  searchTimer = window.setTimeout(async () => {
    if (!q) return showTree();
    const hits = await invoke<Hit[]>("search", { q }).catch(() => []);
    const list = $("list");
    list.replaceChildren();
    for (const h of hits) {
      const a = noteLink(h.path, h.path.replace(/\.md$/, ""));
      a.classList.add("hit");
      const s = el("small");
      s.textContent = h.snippet;
      a.append(s);
      list.append(a);
    }
    if (!hits.length) status("No matches");
  }, 150);
});

document.addEventListener("click", (e) => {
  const a = (e.target as HTMLElement).closest<HTMLElement>("[data-path]");
  if (a) openNote(a.dataset.path!);
});

// ---------- vault ----------
async function openVault(root: string) {
  await flush();
  try {
    files = await invoke<string[]>("open_vault", { root });
  } catch (e) {
    return status(String(e));
  }
  localStorage.vault = root;
  current = null;
  editor.setState(editorState(""));
  showTree();
  status(`${files.length} notes · indexing…`);
  const last = localStorage.lastNote;
  if (last && files.includes(last)) openNote(last);
}

$("pick").addEventListener("click", async () => {
  const root = await invoke<string | null>("pick_vault");
  if (root) openVault(root);
});

listen<{ total: number; changed: number }>("indexed", ({ payload }) => {
  status(`${payload.total} notes · ${payload.changed} re-indexed`);
  showBacklinks();
});

window.addEventListener("beforeunload", () => void flush());

if (localStorage.vault) openVault(localStorage.vault);
