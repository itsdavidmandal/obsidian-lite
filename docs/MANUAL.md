# Obsidian Lite manual

Obsidian Lite edits a **vault**: an ordinary folder of Markdown (`.md`) files. Nothing is locked in: every note is a plain text file you can open with any editor, sync with any tool and keep in git. Existing Obsidian vaults work as they are.

## Install

**From a release (easiest):** download the latest `.deb` or `.AppImage` from the [Releases page](https://github.com/itsdavidmandal/obsidian-lite/releases).

```bash
sudo apt install ./Obsidian*Lite*.deb               # Debian / Ubuntu
# or
chmod +x Obsidian*Lite*.AppImage && ./Obsidian*Lite*.AppImage
```

**From source:** see [Run it](../README.md#run-it) in the README.

You can also open a vault straight from a terminal, optionally with a note:

```bash
obsidian-lite ~/Notes
obsidian-lite ~/Notes "Projects/Plan.md"
```

To try it out, open the demo vault in [`docs/demo-vault`](demo-vault).

## The window

| Left sidebar | Middle | Right panel |
|---|---|---|
| Open vault, **+** new note, **◉** graph, **⚙** settings, search box, file tree | Note name, **Read/Edit**, **Delete**, then the editor | Backlinks and unlinked mentions |

## Keyboard shortcuts

| Keys | Does |
|---|---|
| `Ctrl+O` | Quick switcher: find a note by name, or create one |
| `Ctrl+N` | New note |
| `Ctrl+E` | Switch between editing and reading mode |
| `Ctrl+G` | Graph view |
| `Ctrl+,` | Settings |
| `Ctrl+Click` on a `[[link]]` | Open the linked note |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo (each note has its own history) |
| `Esc` | Close the switcher, graph or settings |

On macOS use `Cmd` instead of `Ctrl`.

## Notes

- **Open:** click a note in the file tree, a search result, a backlink, or use `Ctrl+O`.
- **Write:** just type. The note saves itself a moment after you stop. There's no save button.
- **New:** `+` or `Ctrl+N` creates "Untitled" and selects its name so you can type a real one.
- **New note or folder inside a folder:** right-click the folder in the file tree and pick **New note** or **New folder**. Right-clicking a note uses that note's folder, and right-clicking empty space uses the vault's top level. Empty folders stay in the tree until you add notes.
- **Rename or move:** edit the name at the top and press `Enter`. Use a path to move it, for example `Projects/Plan`. If the name changed, `[[links]]` to the note in other notes are updated too.
- **Delete:** click **Delete**, then **Really delete?** within 3 seconds. The note moves to the vault's `.trash` folder, so you can get it back with your file manager.
- **Changes from other apps** (another editor, git pull, sync) show up by themselves. If the open note changes on disk and you have no unsaved typing, it reloads.

## Links

Write `[[Note name]]` to link to another note. Links match by file name anywhere in the vault, ignoring capital letters, just like Obsidian.

| You write | Links to |
|---|---|
| `[[Plan]]` | `Plan.md`, in any folder |
| `[[Projects/Plan]]` | `Projects/Plan.md` specifically |
| `[[Plan\|the plan]]` | `Plan.md`, shown as "the plan" in reading mode |
| `[[Plan#Goals]]` | `Plan.md` |
| `![[photo.png]]` | shows the image in reading mode |
| `![](https://youtu.be/…)` | shows the video's thumbnail in reading mode; click it to watch in your browser |

Opening a link to a note that doesn't exist creates it.

- **Backlinks** (right panel): every note that links to the open one.
- **Unlinked mentions:** open this section to see notes that mention the note's name without linking to it.

## Reading mode

`Ctrl+E` or **Read** shows the note formatted: headings, lists, task lists, tables, code, quotes, footnotes and images. Links work there with a normal click. Web links open in your browser. Frontmatter (the `---` block at the top) is hidden. Raw HTML in a note is shown as text and never runs.

## Search and tags

- Type in the search box to search note names and text. Each word matches the start of words, so `rock` finds "rocket".
- Start with `#` to search tags: `#idea` finds notes tagged `#idea`, `#ideas` or `#idea/later`.
- Tags are `#words` in the text (not inside code blocks, and not only numbers) plus `tags:` in frontmatter:

  ```yaml
  ---
  tags: [idea, project]
  ---
  ```

## Graph

`Ctrl+G` or **◉** shows every note as a dot and every link as a line. Bigger dots have more links, and the open note is purple. Scroll to zoom, drag to move around, and click a dot to open that note.

## Settings

`Ctrl+,` or **⚙**: theme (follow the system, light or dark), font size and editor width. They're saved automatically.

## Where things are stored

| What | Where |
|---|---|
| Your notes | Your vault folder, as plain `.md` files. Nothing else is written there except `.trash` when you delete a note. |
| Search index | `~/.local/share/dev.obsidianlite.app/index-….db`, one file per vault |
| Settings, last vault and last note | The app's local storage |

The index can always be rebuilt: close the app and delete the `index-….db` file.

### The index (database)

Your notes are never stored *in* the database. The database is a fast lookup table built from your notes, a bit like the index at the back of a book. If it's lost, nothing is lost: the app rebuilds it from the `.md` files.

For every note it keeps:

| It remembers | So that |
|---|---|
| The note's path, last-changed time and size | On the next start, only notes that changed get read again |
| The note's name and text | Search is instant, and unlinked mentions can be found |
| Every `[[link]]` in the note | Backlinks, the graph, and renames can update links |
| Every `#tag` in the note | `#tag` search works |

**When it updates:**

- **You save a note:** only that note's entries are updated.
- **You rename or move a note:** its entries move with it, and notes that linked to it get their `[[links]]` rewritten.
- **You delete a note:** its entries are removed. The file itself goes to `.trash`.
- **Another app changes your notes** (a different editor, git pull, sync): the app notices within about a third of a second and re-reads only the files that changed.
- **You open a vault:** the note list shows immediately, and the index catches up in the background.
- **A new app version changes the index layout:** the old index is thrown away and rebuilt automatically.

**Good to know:**

- The index lives on your computer only. It's outside your vault, so sync tools and git never see it.
- Each vault gets its own index file.
- If search or backlinks ever look wrong, close the app and delete that vault's `index-….db`. The next start rebuilds it.

Technical details, including the table layout and a diagram, are in the README under [How it stores data](../README.md#how-it-stores-data).

## What it skips

Folders starting with a dot (`.git`, `.obsidian`, `.trash`) and `node_modules` are never shown, indexed or watched.

## Troubleshooting

- **A note I edited elsewhere doesn't show the change:** it reloads automatically unless you had unsaved typing in it. Switch to another note and back.
- **Search seems out of date:** reopen the vault. If that doesn't help, delete the index file (see above).
- **Building from source fails with "webkit2gtk not found":** install the system libraries listed in the README.
