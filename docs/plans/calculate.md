# Rot Calculate (`apps/rot-calculate`)

A calculator scratchpad with units on the Numbat engine. Parity:
Qalculate! (expressions, units, currencies, bases, history) / Numbat
(scratchpad) / GNOME Calculator (keypad). Needs: G3 split pane, G5 TextArea
(annotations, custom Highlighter), G13 FileDialog (open/save sheets); S9 trash.

## Features

- Scratchpad (default view): a `TextArea`; every line is evaluated top to
  bottom on each edit (debounced 60 ms via `send_after`), results shown
  right-aligned on the same line (`TextArea::set_annotations`), errors in
  `Tone::Urgent` with Numbat's message in the status bar for the caret's
  line. Variables and functions defined on earlier lines are visible
  below (`let x = 3 km`, `fn f(x) = …`). `#` comments.
- Everything Numbat offers: arithmetic with arbitrary units and
  dimensional checking, conversions (`-> mph`, `to`), SI prefixes,
  constants, math functions, `hex`/`bin`/`oct` output (`-> hex`),
  integer literals `0x..`, `0b..`, date/time arithmetic (`now() + 3 weeks`,
  time zones), percent.
- Currency conversion: exchange rates from the ECB (Numbat's
  `currency` module, fetched by `ureq` on a worker, cached at
  `~/.local/state/rot/calculate/rates.xml` for `calc.rates_hours`);
  offline works with the cached rates and says their date.
- Copy result (Ctrl+Shift+C copies the caret line's result; context
  menu on a line: Copy result / Copy line); Ctrl+Enter inserts the
  current result as a new line.
- Sheets: several named scratchpads in a sidebar `List` (New, Rename F2,
  Delete with confirm, Duplicate); autosaved as `.numbat` text in
  `~/.local/share/rot/calculate/` (sheet = one file); Open/Save As
  exports a sheet anywhere.
- Keypad mode (View › Keypad, Ctrl+K): a `Layout::grid(5)` of `Button`s
  (digits, operators, parentheses, functions, `->`, unit shortcuts) that
  insert at the caret; a programmer row (hex/bin/oct, and/or/xor,
  shifts) shown when `calc.keypad = "programmer"`.
- Precision: results printed with `calc.digits` significant digits;
  exact rational display where Numbat gives one.
- History of evaluated sheets is the sheets themselves (no second store).
- Help (F1) lists syntax with examples; Units dialog: searchable
  `Table` of every unit (name, aliases, dimension) from the Numbat
  context, Enter inserts it.
- Plotting is the `calculate-plot` gap; symbolic algebra/solving is the
  `calculate-solve` gap (Numbat has neither).

## Crate layout

```
src/main.rs       argv: [EXPR] prints the result and exits (CLI mode, exit 1 on error), else window
src/config.rs     calculate.toml, KEYS
src/app.rs        Calculate: sheets list, TextArea, keypad, status, dialogs
src/engine.rs     Engine { ctx: numbat::Context } built once with the prelude; evaluate(sheet text)
                  → Vec<LineResult { line, Ok(String) | Err(String) }>; evaluation runs on a worker
                  with the latest text only (send_latest) and a generation number; per-line
                  statement split = Numbat's parser over the whole text, mapped back to lines
src/highlight.rs  impl rot_ui::Highlighter: Numbat tokens (numbers, units, identifiers,
                  operators, comments, strings) → SynRole; no state across lines needed
src/rates.rs      ECB fetch + cache + age
src/sheets.rs     sheet files: list, load, save (atomic), rename, delete (to Trash, S9)
src/units.rs      UnitModel (TableModel) for the Units dialog
```

## Widgets

Root column: `MenuBar` · `SplitPane`(sheets `List` | column(`TextArea`
(G5: mono, line numbers off, wrap on, `set_annotations`, highlighter) ·
keypad `Container` grid, hidden by default)) · `StatusBar` fields `rates`
(e.g. "EUR rates 2026-12-08"), `mode`. Units dialog: `SearchField` +
`Table`. Preferences: `SpinBox` digits, `ComboBox` keypad kind,
`Switch` currency fetch.

## Config (`calculate.toml`)

```toml
schema = 1
[calc]
digits = 12               # significant digits shown (3..=30)
fetch_rates = true        # download ECB rates; false = no network at all
rates_hours = 12
keypad = "basic"          # basic | programmer
show_keypad = false
sheet = ""                # sheet opened at start ("" = the last used)
[keys]
# new_sheet="Ctrl+N" open="Ctrl+O" save_as="Ctrl+Shift+S" copy_result="Ctrl+Shift+C"
# insert_result="Ctrl+Enter" keypad="Ctrl+K" units="Ctrl+U" delete_sheet=""
```

## Data, state, errors

- Source of truth: sheet text files. The UI never stores results.
- Evaluation is pure on the text; a slow line (e.g. huge factorial) is
  bounded: the worker runs each evaluation with Numbat's default limits,
  and a new edit supersedes the old generation (result ignored).
- Errors: Numbat diagnostics → line annotation `error` + status message
  (`Line 4: unknown identifier 'kmh' — did you mean 'kph'?`); rates fetch
  failure → status note with the cached date, never a modal.

## Dependencies

Crates: `numbat` (library; features: `fetch-exchangerates` off — Rot
fetches with `ureq` itself to control caching and the no-network switch),
`ureq` (rustls), `quick-xml` only if Numbat's rate parser is not public.
Arch `depends`: base set + `ttf-ibm-plex` (mono). No external tools.

## Packaging and catalog

Desktop file `Exec=rot-calculate`, `Categories=Utility;Calculator;`,
`Keywords=calculator;units;convert;currency;`. Append `"rot-calculate"` to
`rot-apps`. CLI mode documented in `USAGE`.

## Build order and commits

1. Engine (evaluate text → line results), CLI mode, unit tests on line
   mapping and errors. Commit "rot-calculate: engine and CLI".
2. Window: TextArea scratchpad with annotations, highlighter, sheets.
   Commit "rot-calculate: scratchpad and sheets".
3. Rates fetch/cache, keypad modes, units dialog, copy/insert result,
   preferences. Commit "rot-calculate: currencies, keypad, units".
4. Packaging, catalog, ARCHITECTURE. Commit "rot-calculate: package".
