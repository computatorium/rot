# Rot Editor (`apps/rot-editor`)

Text and code editor. Parity: gedit (simplicity) / Geany / Kate (code
features). Uses: `Tabs` (closable), `SplitPane`, `TextArea` (with the editing commands this
package adds to rot-ui), `FindBar` + `Matcher`, `FileDialog`, drop target,
`Ui::set_title`; `rot_core::watch`.

## Features

- Documents in closable tabs (`Tabs`, closable); New, Open (multi), Open
  Recent, Save, Save As, Save All, Reload, Close, Close Others; unsaved
  marker `•` in tab and window title; confirm on close/quit naming every
  unsaved file (`MessageDialog::confirm` with one `change` line each).
- Session restore: open files, caret, scroll (`editor.restore_session`).
- Encodings: detect BOM / valid UTF-8, else `chardetng`; decode/encode via
  `encoding_rs`; status bar field shows it; File › Reopen with Encoding,
  Save with Encoding. Line endings LF/CRLF/CR detected, kept, switchable.
- Syntax highlighting for every syntect default syntax (+ TOML, which the
  defaults lack: bundle `TOML.sublime-syntax`), chosen by first-line
  (shebang / modeline), then extension; View › Language overrides.
- Line numbers, current-line highlight, soft wrap toggle, whitespace
  display, right margin at `editor.margin` (0 = off), zoom Ctrl+= / Ctrl+-
  / Ctrl+0 (per window, from the theme's mono size).
- Editing: undo/redo with grouping, auto-indent, indent/unindent
  selection (Tab/Shift+Tab), tabs vs spaces + width (per language
  overrides in config, honoured `.editorconfig` for indent_style,
  indent_size, end_of_line, charset, trim_trailing_whitespace,
  insert_final_newline), bracket matching and auto-close, toggle comment
  (line comment token from the syntax), duplicate/move/delete line,
  join lines, upper/lower case, sort lines, trim trailing whitespace on
  save (config), go to line (Ctrl+G), word completion from open
  documents (Ctrl+Space, popup list).
- Find/replace (FindBar): case, whole word, regex with `$1` captures,
  in selection, wrap, match count, Replace All as one undo step; Find in
  Files (Ctrl+Shift+F): folder + glob, results `Table` (file, line, text),
  Enter opens at the line; worker thread with cancel.
- Split view: the current document side by side (`SplitPane`, two
  `TextArea`s sharing one buffer through `TextArea::share_buffer`).
- Side panel (F9): folder tree (`Tree` over the opened folder, lazy
  children, filtered by `.gitignore` via `ignore` crate) and the
  documents list.
- External change detection (`rot_core::watch` on each file's folder): unmodified
  buffers reload silently; modified ones show a banner row "Changed on
  disk — Reload / Keep mine". Deleted file: banner "Deleted on disk".
- Large files: opens files up to `editor.max_file_mb` (default 64);
  highlighting disabled above `editor.highlight_max_kb` (default 2048).
- Allowed gaps: printing `editor-print`, spell check `editor-spell`, LSP
  `editor-lsp` gap (the TextArea annotation/mark APIs are the hook).

## Crate layout

```
src/main.rs        argv: FILE[:LINE[:COL]]..., --new-window, --help
src/config.rs      SCHEMA (data/editor.schema.toml), semantics(); per-language overrides
src/app.rs         Editor: tabs ↔ docs, menus, commands, dialogs, session
src/doc.rs         Doc { path, encoding, eol, syntax, modified, disk_stamp } + load/save (atomic,
                   keeps mode/owner; refuses to overwrite a newer disk file without confirm)
src/syntax.rs      syntect SyntaxSet/Theme-less highlighting: impl rot_ui::Highlighter with
                   per-line ParseState checkpoints every 64 lines; scope → rot_ui::SynRole map
src/encoding.rs    detect, decode, encode (encoding_rs, chardetng)
src/editorconfig.rs parse .editorconfig chain (ec4rs crate)
src/search.rs      Find in Files worker (ignore::WalkBuilder + regex), cancellable
src/session.rs     state.toml: open docs, carets, recent (bounded 20)
src/complete.rs    word completion index (the popup is `TextArea::complete`)
```

The editing commands themselves live in rot-ui (`textarea/ops.rs`), not
in the app:
- line duplicate, move, delete and join;
- toggle comment with a token from the syntax;
- bracket match and auto-close;
- indent and unindent of the selection;
- upper and lower case;
- sort lines;
- trim trailing whitespace;
- `TextArea::complete(items)`, a completion popup on `WidgetPopup`.

Each command is one undo step, and each has headless tests in rot-ui.
The app maps its commands onto them, so Calculate gets the same
behaviour.

## Widgets

`MenuBar` (File, Edit, View, Search, Document, Help) · `Toolbar` (new,
open, save, undo, redo, find; `editor.toolbar = false` hides) ·
`SplitPane`(side panel `Tabs`[Files: `Tree`, Documents: `List`] | `Tabs`
(closable) of pages each = column(banner row (`Label` + `Button`s,
hidden by default) · `TextArea` (mono, line numbers) · `FindBar`
(hidden until Ctrl+F/Ctrl+H))) · `StatusBar` fields `pos` ("Ln 12, Col
4"), `lang`, `indent`, `encoding`, `eol` (each a clickable field opening
the matching `ComboBox` dialog). Go to line: `DialogSpec::text_field`.
Preferences: generated from the schema (`prefs::preferences_dialog`);
the per-language overrides are a `records` key there.

## Configuration (`data/editor.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[editor]
wrap = false
line_numbers = true
highlight_line = true
show_whitespace = false
margin = 0                 # column of the right margin; 0 = none
tab_width = 4
insert_spaces = true
auto_indent = true
auto_close_brackets = true
trim_trailing_whitespace = false
final_newline = true
restore_session = true
toolbar = true
max_file_mb = 64
highlight_max_kb = 2048
[languages.<syntax name lowercased>]   # e.g. [languages.makefile] insert_spaces = false
# tab_width, insert_spaces, wrap override [editor] for that language
[keys]
# new="Ctrl+N" open="Ctrl+O" save="Ctrl+S" save_as="Ctrl+Shift+S" save_all="Ctrl+Alt+S"
# reload="" find_replace="Ctrl+H" find_next="F3" find_previous="Shift+F3"
# find_in_files="Ctrl+Shift+F" goto_line="Ctrl+G" toggle_comment="Ctrl+/" duplicate_line="Ctrl+D"
# delete_line="Ctrl+Shift+K" move_line_up="Alt+Up" move_line_down="Alt+Down" complete="Ctrl+Space"
# zoom_in="Ctrl+=" zoom_out="Ctrl+-" zoom_reset="Ctrl+0" side_panel="F9" split="F8"
# wrap="Alt+Z"
```

Editing keys (`TextArea` built-ins: arrows, Home/End, Ctrl+Home/End,
word moves, Shift selection) and tab switching (`Tabs`: Ctrl+PageUp/Down)
are toolkit behaviour, not commands, and not in `[keys]`.

## Data, state, errors

- The buffer lives in the `TextArea` (rope); `Doc` holds file facts only.
  Save = `TextArea::text()` → encode → `atomic_write` preserving
  permissions; if the disk mtime/size differs from `disk_stamp`, ask.
- Errors: unreadable/undecodable file → status bar + the file opens
  read-only as UTF-8 lossy only after explicit "Open anyway"; save
  failure keeps the buffer modified and says why (permission → "Save As
  elsewhere"). No root editing (`editor-admin` gap; never `sudo`).

## Dependencies

Crates: `syntect` (default-features off; `default-syntaxes`, `parsing`,
`regex-fancy`), `regex`, `encoding_rs`, `chardetng`, `ec4rs`, `ignore`.
Arch `depends`: `fontconfig libxkbcommon inter-font ttf-ibm-plex rot-data`.

## Packaging and catalog

Desktop file `Exec=rot-editor %F`, `Categories=Utility;TextEditor;Development;`,
`MimeType=text/plain;text/x-csrc;text/x-chdr;text/x-c++src;text/x-python;text/x-rust;text/markdown;application/x-shellscript;application/json;application/toml;application/xml;text/css;text/html;text/x-makefile;`.
Default for `text/plain` in `rot-mimeapps.list`. Append `"rot-editor"` to `rot-apps`.

## Build order and commits

1. Skeleton, Doc load/save with encodings/EOL, tabs, menus, unsaved
   handling, session. Commit "rot-editor: documents, tabs, session".
2. Syntax highlighting, editing commands, editorconfig, preferences.
   Commit "rot-editor: code editing".
3. FindBar find/replace, Find in Files, go to line, completion. Commit
   "rot-editor: search".
4. Side panel tree, split view, external-change banner. Commit
   "rot-editor: side panel, split, disk changes".
5. Packaging, catalog, ARCHITECTURE. Commit "rot-editor: package".
