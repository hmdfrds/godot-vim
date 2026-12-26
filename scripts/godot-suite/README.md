# Behaviour suite

Real Godot editors, headless, typing real key events into the script and
shader editors, with godot-vim loaded. Each case states what the buffer, the
caret, the status bar and the completion popup must look like afterwards, or
says that they must match what vanilla Godot did with the same keys. CI runs
it on every Godot version in its matrix; failures that are known are pinned
per version in `known-failures.txt`, and the job fails when that set changes
in either direction.

Nothing here ships: `scripts/assemble-addon.sh` copies named files only.

## Running it

```sh
cargo build --release --locked
./scripts/godot-suite.sh --godot ~/.cache/godot-bins/Godot_v4.7.2-stable_linux.x86_64
```

| Flag | What |
|---|---|
| `--godot BIN` | the Godot editor binary (or `GODOT=BIN`) |
| `--lib FILE` | the library to test (default `target/release/` or `$CARGO_TARGET_DIR/release/`) |
| `--addon DIR` | a ready `addons/godot_vim` folder instead, such as an unpacked release zip |
| `--only a,b` | these cases only; the pin check covers only them |
| `--cases FILE` | an ad hoc case file, for exploring; same format |
| `--jobs N` | editors at once (default 4, at most `nproc`); changes the time only |
| `--keep DIR` | keep projects, logs and snapshots in DIR (absent or empty); otherwise a temp dir is deleted on exit |
| `--record [--out DIR]` | run the `oracle: "vanilla"` cases in vanilla Godot and write `vanilla/<godot>.jsonl` (or into DIR) |
| `--bless` | rewrite this Godot's lines in `known-failures.txt` from the run |
| `--print ID` | run one case and print its snapshots as a ready `expect` block |
| `--notes` | the pins and their reasons per version, as Markdown for release notes |
| `--corpus [--out DIR]` | record the vanilla typing corpus into `corpus/<godot>.jsonl` (or into DIR); see "Typing corpus" |
| `--realtime` | drop `--fixed-fps 60`; a diagnostic, never for recording or CI |
| `--profile engine-insert` | every case with the hidden setting `plugins/GodotVim/debug/engine_insert` on, so the engine types Insert mode as 1.x did; the pins are in `known-failures-engine-insert.txt`, and `--bless` rewrites that file. Not with `--record` or `--corpus` |
| `--profile godotundo-off` | every case with the hidden setting `plugins/GodotVim/debug/godot_undo` at `"off"`, so Godot's undo and redo are recorded as new changes, as in 2.0, and nothing is counted: a row that states `undo` counters above 0 fails here; the pins are in `known-failures-godotundo-off.txt`. Not with `--record` or `--corpus` |

Every local binary in turn:
`for g in ~/.cache/godot-bins/Godot_v*; do ./scripts/godot-suite.sh --godot "$g"; done`.
Scratch space is one project copy per running case plus the logs; set
`TMPDIR` or pass `--keep` to keep it off a small `/tmp`.

Exit codes: 0 when the failing set is as pinned, 1 when it changed (or a
recording failed), 2 when the run could not happen (import, guard,
self-test, warm-up, a malformed case file).

## What a run does

1. Assembles the addon with `assemble-addon.sh`, builds a project from this
   directory (`project.godot`, `main.gd`, `main.tscn`, `t.gdshader`, the
   probe) and imports it once.
2. Runs `addons/suite_probe/self_test.gd`, which checks `compare.gd` on fixed
   inputs.
3. Starts one warm-up editor, which builds the documentation cache, writes
   the editor settings file every case starts from, and lists every editor
   setting's name.
4. Per case: a fresh copy of the imported project, fresh HOME and XDG dirs
   (checked to lie in the run dir, by the runner and again by the probe),
   the case's fixture, then `godot --headless --editor --fixed-fps 60` with
   its own LSP and DAP ports. The probe opens the case, types the keys,
   takes snapshots, compares, prints `SUITE: PASS|FAIL|SKIP <id>` and
   `SUITE-OBS <json>`, puts every tab back to its loaded text so nothing is
   saved, and quits. A watchdog ends a case after 90 s.
5. The log gate: every `ERROR:`, `WARNING:`, `SCRIPT ERROR:`, `SHADER ERROR:`,
   `UNKNOWN ERROR:` or `panicked at` line fails the case's `:log` channel,
   unless `allow-log.txt` allows it or vanilla printed the same line for the
   same case.
6. The pin check against `known-failures.txt` for the running version.

## Cases

`cases.jsonl` holds one JSON object per line, and every line starts with
`{"id": "`. Write `": "` and `", "` with one space, as the file does; the
runner reads `id`, `oracle` and `fixture` with grep.

| Field | Default | Meaning |
|---|---|---|
| `id` | required | kebab-case, stable; never renamed or reused. History cases are `issue<N>-...`, fast variants end in `-fast` |
| `desc` | required | one line |
| `issue` | | the GitHub issue the case guards |
| `file` | `"gd"` | `"gd"` edits `main.gd` in the script editor, `"shader"` edits `t.gdshader` |
| `line`, `row`, `col` | `"\t"`, 0, end of row | line form: `line` (may hold `\n`) goes inside `func _ready() -> void:` at line 4, followed by `\tpass`; snapshots count rows from line 4 and leave out the `\tpass` |
| `text`, `caret` | | text form: the whole buffer and an absolute `[row, col]` |
| `start` | `"normal"` | `"insert"`: godot-vim presses `a` (at the end of the line) or `i`, so typing starts in Insert at the same caret vanilla has |
| `keys` | required | Vim notation, as a string or a list of strings |
| `vkeys` | `keys` | the keys for vanilla, when they must differ; the `end` snapshot is then not compared with vanilla |
| `vanilla_keys` | | the keys vanilla types for the same result, such as the replayed keys typed live when the plugin runs `.` or a macro (`qa(xq@a` against `(x(x`); every snapshot, `end` included, is compared with vanilla. Not with `vkeys` |
| `gap_ms`, `settle_ms` | 120, 600 | wait after each key; length of `<wait>` |
| `settings_before` | | Godot editor settings applied before the file opens; godot-vim keys are refused |
| `settings` | | Godot editor settings applied after setup, before the keys |
| `shortcuts` | | Shortcuts overrides, `{"action": ["S-Tab"]}`; an editor shortcut goes by its path, `script_text_editor/duplicate_lines` |
| `sets` | | named groups of settings for `<set:NAME>`; may hold godot-vim keys |
| `carets` | | extra carets `[[row, col]]`, as Alt+click adds them |
| `fixture` | | a directory under `fixtures/` installed before the editor starts |
| `delivery` | `"push"` | `"input"` sends keys through `Input.parse_input_event`, which also sets key state; the key takes effect a frame later. Mouse steps always go through `Input` |
| `modifier_events` | false | Shift, Ctrl, Alt and Meta go out as keys of their own around the chord, as X11 sends them |
| `chord_unicode` | false | Ctrl and Alt chords carry their character, as X11 sends them without an input method |
| `log_once` | | a regex (no `"` or `\`) that exactly one line of the case's log must match, or the `:log` channel fails; for a once-only notice |
| `log_none` | | a regex (no `"` or `\`) that no line of the case's log may match, or the `:log` channel fails; for a notice that must not show |
| `unchanged` | false | the keys are meant to change nothing (see the vacuity guard) |
| `disk` | false | snapshots also hold the case file's text on disk |
| `min_godot` | | below this version the case prints `SKIP` |
| `oracle` | | `"vanilla"`: compare with vanilla Godot's recording for this exact Godot |
| `compare` | `["text", "caret", "popup", "focus"]` | fields compared with vanilla; `carets` goes with `caret`. `dirty`, `selection` and `folded` are taken only when `compare`, `expect` or `by_godot` names them, `undo` when `expect` or `by_godot` does |
| `expect` | | `{"snapshot": {"field": value}}`, stated values |
| `by_godot` | | `{"4.5-stable": {"snapshot": {"field": value}}}`, merged over `expect` on that version |
| `note` | | why the expectation is what it is; required for a stated difference from vanilla |

### Keys

A plain character types itself (US layout). `<CR>`, `<Esc>`, `<Tab>`,
`<BS>`, `<Del>`, `<Insert>`, `<Up>`, `<Down>`, `<Left>`, `<Right>`, `<Home>`,
`<End>`, `<PageUp>`, `<PageDown>`, `<Space>`, `<kEnter>`, `<lt>` and `<F1>`
to `<F12>` are one key each, with `C-`, `S-`, `A-` and `M-` prefixes:
`<C-v>`, `<S-Tab>`, `<C-Space>`. `keys.tsv` defines every key, and a cargo
test checks that each row decodes to what its notation names. Anything that
is not a key name is typed literally, as in Vim.

Harness steps, none of them a Vim key name:

| Step | Effect |
|---|---|
| `<wait>`, `<wait:N>` | `settle_ms`, or N ms, as `ceil(N * 60 / 1000)` frames |
| `<snap:NAME>` | take a snapshot |
| `<confirm>` | `CodeEdit.confirm_code_completion()`, as a click on a popup row |
| `<now>` | the next key goes out in the same frame as the step before it |
| `<same>` | the key before it is pressed and released at once, and the next key goes out in the same frame: `a<same>b<same>c` reaches Godot as one frame, so no deferred signal runs between the keys |
| `<set:NAME>` | apply `sets[NAME]`, wait 90 frames, then notify every node of the change, as the Settings dialog does; `plugins/GodotVim/enabled` off and on runs godot-vim's disable and enable |
| `<reopen>` | open `main.gd` again, as a double click in the FileSystem dock does, and wait for godot-vim to attach unless a `<set:NAME>` turned it off; later steps and snapshots use that tab (`gd` cases only) |
| `<away>` | switch the script editor to `res://two.gd` (fixture `save-two`) and focus it, so godot-vim detaches from `main.gd`; `<reopen>` comes back (`gd` cases only) |
| `<E-key>` | the key as a key-repeat event |
| `<undo>`, `<redo>` | `CodeEdit.undo()`, `redo()`, as Edit > Undo and the context menu call them |
| `<reloadclear>` | `main.gd`'s text on disk into the CodeEdit with `set_text`, then `clear_undo_history()` and `tag_saved_version()` in the same frame, as Godot opens a shader or text file (`text_shader_editor.cpp` `set_edited_code`) |
| `<select:R1,C1,R2,C2>` | `CodeEdit.select()` from row R1, column C1 to the caret at row R2, column C2 |
| `<press:R,C>`, `<release:R,C>` | the left button down or up at row R, column C |
| `<move:R,C>` | the pointer to row R, column C, with the left button in its mask while it is down |
| `<click:R,C>` | a press and a release in consecutive frames |

Rows count as `caret` counts them, and a step outside the text fails the
case. A key costs two frames (press, release) plus the gap; so do `<undo>`,
`<redo>`, `<reloadclear>`, `<select>` and the mouse steps. Snapshots are `start` (after
setup), every `<snap:NAME>`, and `end` (400 ms after the last step).

Mouse steps take `S-`, `C-` and `A-` prefixes (`<S-click:1,4>`) and always reach
Godot through `Input.parse_input_event`, whatever the case's `delivery`: a
headless viewport reads the pointer from `Input`, which `push_input` never
moves, and TextEdit's press and drag read it there. The pointer goes to the
caret position for row R, column C: the right edge of the
`TextEdit.get_rect_at_line_column` rect (its left edge at column 0),
half-way down the line. The rect is the character before the column, so its
centre would land a column early. Like a key, an event takes effect a frame
after it is sent.

### Snapshot fields

| Field | Content | Compared |
|---|---|---|
| `text` | the lines (line form: from line 4, without `\tpass`) | stated, and with vanilla by default |
| `caret`, `carets` | main caret `[row, col]`, caret count | stated, and with vanilla by default |
| `top` | the first visible line, counted as `caret` counts rows | stated only |
| `popup` | `false`, or the highlighted row's text | stated, and with vanilla by default |
| `focus` | `""` while the case's CodeEdit has focus, else the focus owner's class, plus `[dialog 'Title']` per visible dialog | stated, and with vanilla by default |
| `mode` | the mode word when the whole status bar is one of its mode forms, else `null` | stated only |
| `bar` | the status bar text, verbatim | stated only |
| `closed` | true once the case's CodeEdit is freed (`:q`, a tab close), until a `<reopen>` | stated only |
| `disk` | the case file on disk, when the case sets `disk` | stated only |
| `dirty` | `get_version() != get_saved_version()`: what the tab's `(*)` shows | stated, and with vanilla when named in `compare` |
| `selection` | `null` when nothing is selected, else Godot's selection mode (`none`, `shift`, `pointer`, `word`, `line`) and `[origin_row, origin_col, caret_row, caret_col]` per caret with a selection: `["none", [0, 5, 1, 6]]` | stated, and with vanilla when named in `compare` |
| `folded` | `get_folded_lines()`, sorted, counted as `caret` counts rows | stated, and with vanilla when named in `compare` |
| `undo` | how often Godot's undo met Vim's undo history in the case's CodeEdit since godot-vim attached to it, from `GodotVimCore.debug_undo_counters`: `label_hit`, `label_miss`, `split_ok`, `split_miss`, `route_miss`, `route_preattach`, `label_wrong`, `label_unchecked`, `native_eligible`, all nine; `null` in vanilla and when godot-vim counts nothing | stated only |

A stated `mode` never passes on a message: when the bar shows "3 lines
yanked" the reading is `null` and the case says so. State `bar` where a
message is the point. Option counts, node names, undo state and geometry
are never recorded, except the `undo` counters, stated only. `dirty`,
`selection`, `folded` and `undo` are taken only in the
cases that name them, so no other case's recording or digest changes.

## Expectations

- **Stated** (`expect`, `by_godot`): Vim behaviour across Godot's edits,
  history issues, godot-vim's own features. Written by hand and reviewed;
  nobody runs Vim to produce them.
- **Vanilla** (`oracle: "vanilla"`): where Godot decides, such as popup keys,
  pairs, Enter and indent. `--record` writes `vanilla/<godot>.jsonl`: a
  header (format, fps, root size, final settle, a hash of the template files
  and `keys.tsv`) and one line per case with a hash of the case's inputs.
  A changed case, template or probe format fails the case with "no
  recording, or a stale one". `--record --only a,b` replaces those lines
  only. CI never records into the tree; its weekly and manual runs record
  into an artifact.
- **Vacuity guard.** `--record` refuses a case whose `end` equals its `start`
  although the keys type text, unless the case says `unchanged`.
- **Intentional differences** from vanilla are stated with a `note`, so
  `known-failures.txt` lists defects only.

## Typing corpus

`--corpus` runs one vanilla editor that types every key sequence of
`addons/suite_probe/corpus.gd` into the script editor and writes
`corpus/<godot>.jsonl`, for a cargo test that checks a model of Godot's
typing rules against it. The sequences come from a fixed seed with a
generator of its own, so every Godot version gets the same 2,000: printable
keys with pairs and quotes, Enter after a colon, typing in comments and
strings, Backspace and Delete next to pairs, Tab and Shift+Tab with and
without a selection, a printable, Backspace or Delete over a selection,
Home, and Ctrl+Enter and Ctrl+Shift+Enter (`o` and `O`), over three fixture
texts (one indented with spaces).
Code completion is off, so no popup takes a key. Each sequence starts from
the fixture's text with its undo history cleared; a key is a press, a frame,
a release and a frame.

The first line holds the format, the Godot version, the seed, the count, the
fixture texts and the settings. Each other line is one sequence:

| Field | Meaning |
|---|---|
| `n` | its number |
| `f` | the fixture, an index into the header's `fixtures` |
| `at` | the caret `[row, col]`, or a selection `[row, col, row, col]` from its origin to the caret; rows count from the top of the text |
| `keys` | Vim notation, as in cases |
| `edit` | `[first row, rows replaced, [new rows]]`: what the keys changed in the fixture's lines |
| `caret` | the caret after the keys |
| `sel` | the selection origin after the keys, when one is left |

Record it again with the vanilla recordings whenever a Godot row moves.

`cargo test` replays every file on the mock typing as Godot
(`src/testing/mock_text_edit/godot_types.rs`, with the production Enter and
Home ports), and checks that each CI suite Godot has a corpus and stored
hashes of the Godot functions those rules follow.
`scripts/check-godot-rules.sh --godot-src DIR TAG` compares the functions at
a tag with `scripts/godot-rules.txt`; when one changed it prints what to
run (the corpus, the `rp-` rows) before `--store TAG`.

## Replays

[REPLAYS.md](REPLAYS.md) lists what `.`, counts, macros and mappings type,
whether Godot or the engine types it, by which rule, and the cases that hold
it. Keep it with a change to either side.

## Pins

```
4.7.2-stable::issue34-race 9ef5d99c   # completion accepted in the same frame as the next key: ...
4.5-stable::doc-k:log   # CanvasItem RID and ObjectDB instances leak at exit after K on 4.5; ...
```

One line per Godot version, case and channel. The behaviour channel carries
an 8-hex digest of every compared value the case observed, so a pinned case
that fails differently shows up. The `:log` channel has no digest.

| Outcome | Meaning |
|---|---|
| NEW FAILURE | a case fails that is not pinned: fix it, or pin it with its issue |
| NOW PASSING | a pinned case passes: confirm the fix and delete the line |
| CHANGED FAILURE | a pinned case fails with a different digest: read `SUITE-OBS`, then re-pin |
| PINNED BUT SKIPPED | a pinned case is skipped on this version: delete the line |

Every outcome fails the run. Every pin needs a reason after `#`; `--bless`
keeps the reasons it has and writes `TODO` on new lines, which the check
rejects. A failing job prints the exact lines to add, so a version without a
local binary can be updated by hand. If a canary (`canary-*`,
`setup-undo-floor`) fails, the run says `HARNESS BROKEN` first.

## Logs

`allow-log.txt` lines are `<godot-prefix> <case or *> <regex>`; the prefix
matches the start of the version, so `4.5` covers 4.5-stable and any 4.5
patch. `--record` writes the problem lines vanilla printed to
`vanilla/<godot>.log`, and a plugin run allows exactly those lines for that
case.

## Fixtures

`fixtures/<name>/` may hold:

| Path | Installed as |
|---|---|
| `res/` | files in the project root, such as `res://.godot-vimrc` (loaded under the Sandbox) |
| `user/` | files in `user://`, such as the trusted `user://.godot-vimrc` |
| `home/` | files in HOME |
| `project.godot` | appended to the project's `project.godot`, such as an `[editor_overrides]` section |
| `config/godot/` | files in Godot's config dir, such as the notice ledger `godot_vim_notices.cfg` |
| `config/settings.txt` | `key = value` lines in Godot's text format, merged into the settings file; every key must be a registered setting. The way to set godot-vim's settings at startup |
| `config/editor_settings.tres` | a whole settings file, only for `upgrade-*` cases; made once by an old release (`upgrade-textwidth`: godot-vim 1.8.0 on Godot 4.5-stable) |

## Rules

- A snapshot taken while a timer is pending stays at least 6 frames (100 ms)
  from the timer's end: Godot's popup opens 17 frames after the last key,
  `timeoutlen` counts frames too. Results near a boundary move between
  `--fixed-fps` and `--realtime`.
- Waits are frames, not conditions, so a popup that opens too early fails.
- Fresh editor per case; files are restored by copying the project, never by
  undoing. Never keep a project copy across cases.
- A case that saves types valid code: Godot reloads saved scripts, and an
  invalid one logs a `SCRIPT ERROR`.
- Headless editors have no clipboard, IME, floating windows or real mouse;
  those stay out of the suite. The mouse steps are events through `Input`,
  left button only.
- A fast variant is its own case with `gap_ms: 20, settle_ms: 0`.
- Texts in cases: no em dashes, no paths into other docs.

## Versions

CI runs the suite and the smoke test on 4.5-stable (the floor) and the latest
patch of each later minor (4.6.3-stable, 4.7.2-stable, 4.8-stable). A snapshot
of the next minor runs as advisory (`dev: true` in the matrix); there is none
now. Each binary is pinned by SHA-512 in `.github/workflows/ci.yml`. Recordings and pins are keyed by the
version the running editor reports.

Moving a version: a blocking row moves in place to its minor's new stable
patch, at most monthly, in one change (record, bless, review the recording
diff); the dev row moves at each beta or on demand; 4.5-stable stays while
the plugin's minimum is 4.5. An older patch keeps a row only while it alone
exercises a workaround. Delete the old version's recording file and pin
lines in the same change.

The same change records Godot's undo history on the new version with
`scripts/godot-undo-trace.sh --godot BIN --record`, which writes
`scripts/godot-undo-trace/recorded/<godot>.txt`. A cargo test runs the same
steps on `MockTextEdit` and fails where the mock reads differently from any
recording; delete the old version's file with the rest.

## Earlier ids

Cases ported from the earlier live harnesses, with the ids they had there:
`P-` and `V-` from the Insert-mode suite; `a`, `b`, `c`, `d` and `s` from
the `:source` sets, `vimrc` and `configpath` from the editor_overrides
checks; `X-`, `XP-`, `XF-` and `J-` from the extra Insert typing sets of two
prototype builds (B: B's set, A: A's set) and a review set; the others from
the completion set. Fast variants come from the old fast profile. A case
named twice merges rows that were the same; `-a` and `-b` split two ids that
differed only in case.

| Case | Earlier ids |
|---|---|
| `type-word` | `P-type` |
| `type-word-fast` | `P-type`, fast |
| `enter-after-func` | `P-enter-func` |
| `enter-after-func-fast` | `P-enter-func`, fast |
| `enter-in-parens` | `P-enter-paren` |
| `enter-in-braces` | `P-enter-brace` |
| `enter-in-brackets` | `P-enter-bracket` |
| `issue20-gd-typed` | `P-enter-typed-brace` |
| `enter-after-todo` | `P-enter-todo` |
| `enter-after-comment` | `P-enter-comment` |
| `enter-mid-line` | `P-enter-mid` |
| `enter-no-autoindent` | `P-enter-noai` |
| `enter-no-autoindent-runtime` | `P-enter-noai-rt` |
| `pair-paren` | `P-pair-paren` |
| `pair-paren-fast` | `P-pair-paren`, fast |
| `pair-bracket` | `P-pair-bracket` |
| `pair-brace` | `P-pair-brace` |
| `pair-dquote` | `P-pair-dquote` |
| `pair-squote` | `P-pair-squote` |
| `pair-overtype` | `P-pair-overtype` |
| `pair-overtype-fast` | `P-pair-overtype`, fast |
| `pair-overtype-x` | `P-pair-overtype-x` |
| `pair-bs` | `P-pair-bs` |
| `pair-before-dot` | `P-pair-before-dot` |
| `pair-in-comment` | `P-pair-comment` |
| `pair-docstring` | `P-pair-docstring` |
| `pair-off` | `P-pair-off` |
| `pair-off-runtime` | `P-pair-off-rt` |
| `tab-indent` | `P-tab` |
| `stab-indent` | `P-stab` |
| `bs-indent` | `P-bs-tabs` |
| `tab-indent-spaces` | `P-tab-spaces` |
| `stab-indent-spaces` | `P-stab-spaces` |
| `bs-indent-spaces` | `P-bs-spaces` |
| `home-first-column` | `P-home` |
| `home-twice` | `P-home2` |
| `shift-left` | `P-sleft` |
| `shift-right` | `P-sright` |
| `ctrl-bs` | `P-cbs` |
| `ctrlz-typing` | `P-undo-run` |
| `ctrlz-typing-fast` | `P-undo-run`, fast |
| `palette` | `P-palette` |
| `comp-delay` | `P-comp-delay` |
| `comp-delay-fast` | `P-comp-delay`, fast |
| `comp-enter-at-once` | `P-comp-fast-enter`, completion `d3` |
| `comp-enter-at-once-fast` | `P-comp-fast-enter`, fast |
| `comp-enter` | `P-comp-enter`, completion `1` |
| `comp-enter-fast` | `P-comp-enter`, fast |
| `comp-down-enter` | `P-comp-down-enter`, completion `2` |
| `comp-down-enter-fast` | `P-comp-down-enter`, fast |
| `comp-tab` | `P-comp-tab`, completion `5` |
| `comp-tab-fast` | `P-comp-tab`, fast |
| `comp-replace` | `P-comp-replace`, completion `9` |
| `comp-replace-fast` | `P-comp-replace`, fast |
| `comp-replace-down` | `P-comp-replace-down`, completion `9b` |
| `comp-enter-tail` | `P-comp-enter-tail`, completion `9c` |
| `comp-pgdn` | `P-comp-pgdn`, completion `x7` |
| `comp-pgdn-fast` | `P-comp-pgdn`, fast |
| `comp-query` | `P-comp-query`, completion `x6` |
| `comp-nodepath` | `P-comp-nodepath`, completion `10` |
| `comp-accept-no-enter` | `P-comp-noenter` |
| `comp-accept-no-enter-tab` | `P-comp-noenter-tab` |
| `dot-insert` | `V-dot-insert` |
| `count-insert` | `V-count-insert` |
| `dot-pair` | `V-dot-pair` |
| `dot-o` | `V-dot-o` |
| `o-esc-indent` | `V-ai-strip` |
| `dot-cw` | `V-dot-cw` |
| `macro-insert` | `V-macro` |
| `macro-accept-ctrl-y` | `V-macro-accept` |
| `macro-accept-enter` | `V-macro-accept-cr` |
| `jk-escape` | `V-jk` |
| `jk-timeout` | `V-j-timeout` |
| `abbrev-space` | `V-abbrev` |
| `tw-comment` | `V-tw-comment` |
| `tw-code` | `V-tw-code` |
| `creg` | `V-creg` |
| `ctrl-o-dd` | `V-co-dd` |
| `cw` | `V-cw` |
| `ctrl-u` | `V-cu` |
| `ctrl-u-twice` | `V-cu2` |
| `dot-replace` | `V-replace` |
| `block-insert` | `V-block-I` |
| `multicursor-gb` | `V-mc-gb` |
| `multicursor-alt-click` | `V-mc-alt` |
| `undo-insert-session` | `V-undo-session` |
| `ctrlz-insert-session` | `V-ctrlz-session` |
| `ctrl-n-popup` | `V-cn` |
| `comp-down-early` | completion `2r` |
| `comp-down-down-up` | completion `3` |
| `comp-ctrl-n` | completion `4` |
| `comp-down-tab` | completion `6` |
| `comp-ctrl-y` | completion `7` |
| `comp-exact-enter` | completion `8` |
| `comp-sticky-row` | completion `11` |
| `comp-down-kenter` | completion `x1` |
| `comp-down-repeat` | completion `x2` |
| `comp-ctrl-p` | completion `x3` |
| `comp-filter-typed` | completion `x4` |
| `comp-down-stab` | completion `x5` |
| `comp-pgdn-pgup` | completion `x8` |
| `comp-accept-tab-only-enter` | completion `t1` |
| `comp-accept-tab-only-enter-tab` | completion `t2` |
| `comp-accept-tab-only-tab` | completion `t3` |
| `comp-accept-tab-only-down-enter` | completion `t4` |
| `comp-accept-tab-only-kenter` | completion `t5` |
| `comp-replace-no-stab` | completion `t6` |
| `comp-accept-space` | completion `t7` |
| `comp-query-alt-space` | completion `t8` |
| `comp-accept-empty` | completion `t9` |
| `comp-old-defaults-enter` | completion `r1` |
| `comp-old-defaults-enter-tail` | completion `r2` |
| `comp-old-defaults-senter-tail` | completion `r3` |
| `comp-old-defaults-down-tab` | completion `r4` |
| `comp-enter-before-delay` | completion `d1` |
| `comp-esc-in-delay` | completion `d2` |
| `comp-bs-closes` | completion `d4` |
| `comp-query-at-once-enter` | completion `d5` |
| `comp-bs-after-space` | completion `d6` |
| `comp-esc-a-in-delay` | completion `d7` |
| `comp-delay-short` | completion `d8` |
| `comp-disabled-enter` | completion `d9` |
| `comp-disabled-query` | completion `d10` |
| `comp-ctrl-e-in-delay` | completion `d11` |
| `comp-delay-long` | completion `d12` |
| `comp-enter-dot` | completion `dot1` |
| `comp-replace-dot` | completion `dot2` |
| `comp-enter-macro` | completion `mac1` |
| `comp-replace-macro` | completion `mac2` |
| `comp-two-carets` | completion `m1` |
| `comp-esc-open-next-frame` | completion `e15a` |
| `comp-esc-in-delay-next-frame` | completion `e15b` |
| `comp-esc-a-in-delay-next-frame` | completion `e15c` |
| `comp-semicolon` | completion `e19` |
| `comp-esc-open-shader` | completion `s15` |
| `comp-semicolon-shader` | completion `s19` |
| `comp-enter-shader` | completion `s1` |
| `comp-query-at-once` | completion `q0` |
| `jk-comp-enter` | completion `jk1` |
| `jk-comp-ob-enter` | completion `jk2` |
| `jk-comp-escape` | completion `jk3` |
| `jk-comp-down-enter` | completion `jk4` |
| `jk-comp-continue` | completion `jk5` |
| `jk-comp-ob-tab` | completion `jk6` |
| `comp-query-replace` | completion `q1` |
| `comp-query-vreplace` | completion `q2` |
| `comp-query-after-word` | completion `q3` |
| `comp-replace-mode-enter` | completion `q4` |
| `ctrl-at-inserts-last` | completion `q5` |
| `vimrc-user-startup` | `s11` |
| `source-unmapped` | `s6` |
| `source-bare` | `a1`, `s1` |
| `source-myvimrc` | `a2`, `s2` |
| `source-res-file` | `a3`, `s3` |
| `source-missing` | `a4`, `s4` |
| `source-bang-file` | `a5`, `s5` |
| `source-range` | `a6`, `s7` |
| `source-bang-alone` | `a7`, `s8` |
| `source-range-file` | `a8`, `s9` |
| `source-comment` | `a9`, `s10` |
| `source-user-file` | `a10` |
| `source-home-refused` | `a11` |
| `source-current-script` | `a12` |
| `source-shader-tab` | `a13`, in the shader editor |
| `source-panelmap` | `a14` |
| `source-project-bare` | `b1` |
| `source-project-colon-map` | `b2` |
| `source-project-myvimrc` | `b3` |
| `source-project-disabled` | `b4` |
| `source-project-trusted` | `b5` |
| `source-project-disabled-file` | `b6` |
| `source-home-unrestricted` | `c1` |
| `source-abs-project` | `c2` |
| `source-dotdot-project` | `c3` |
| `source-relative` | `c5` |
| `source-project-cmd-map` | `d1` |
| `source-project-home-map` | `d2` |
| `source-project-bs-map` | `d3` |
| `override-project-vimrc` | `vimrc` |
| `override-config-path` | `configpath` |
| `x-enter-paren-spaces` | `X-enter-paren-spaces`, B |
| `x-enter-bracket-mid` | `X-enter-bracket-mid`, B |
| `x-enter-comment-colon` | `X-enter-comment-colon`, B |
| `x-enter-paren-noai` | `X-enter-paren-noai`, B |
| `x-enter-mid-space` | `X-enter-mid-space`, B |
| `x-o-colon-a` | `X-o-colon`, B |
| `x-o-colon-b` | `X-O-colon`, B |
| `x-o-noai` | `X-o-noai`, B |
| `x-pair-in-string` | `X-pair-in-string`, B |
| `x-quote-in-string` | `X-quote-in-string`, B |
| `x-docstring-bs` | `X-docstring-bs`, B |
| `x-docstring-skip` | `X-docstring-skip`, B |
| `x-pair-on-rt` | `X-pair-on-rt`, B |
| `x-home-blank` | `X-home-blank`, B |
| `x-home-mid` | `X-home-mid`, B |
| `x-undo-enter` | `X-undo-enter`, B |
| `x-undo-twice` | `X-undo-twice`, B |
| `xv-macro-pair` | `X-macro-pair`, B |
| `xv-macro-pair-dot` | `X-macro-pair-dot`, B |
| `xv-macro-enter-pair` | `X-macro-enter-pair`, B |
| `xv-dot-pair-dot` | `X-dot-pair-dot`, B |
| `xv-dot-enter-pair` | `X-dot-enter-pair`, B |
| `xp-ctrl-shift-down` | `XP-ctrl-shift-down`, A |
| `xp-ctrl-v` | `XP-ctrl-v`, A |
| `xp-shift-enter` | `XP-shift-enter`, A |
| `xp-ctrl-bs` | `XP-ctrl-bs`, A |
| `xp-ctrl-enter` | `XP-ctrl-enter`, A |
| `xp-esc-popup` | `XP-esc-popup`, A |
| `xp-insert-key` | `XP-insert-key`, A |
| `x-dot-bs` | `X-dot-bs`, A |
| `x-dot-arrow` | `X-dot-arrow`, A |
| `x-undo-arrow` | `X-undo-arrow`, A |
| `x-dot-tab` | `X-dot-tab`, A |
| `x-dot-enter` | `X-dot-enter`, A |
| `x-count-enter` | `X-count-enter`, A |
| `x-jk-popup` | `X-jk-popup`, A |
| `x-cw-dot` | `X-cw-dot`, A |
| `x-ct-dot` | `X-ct-dot`, A |
| `x-creg-dot` | `X-creg-dot`, A |
| `x-macro-pair-closed` | `X-macro-pair`, A |
| `x-macro-ai` | `X-macro-ai`, A |
| `x-dot-comp` | `X-dot-comp`, A |
| `x-dot-pair-x` | `X-dot-pair-x`, A |
| `x-ctrlz-insert` | `X-ctrlz-insert`, A |
| `x-sel-undo` | `X-sel-undo`, A |
| `x-mc-native` | `X-mc-native`, A |
| `x-dot-insert-fast` | `XF-dot-insert`, fast `dot-insert` |
| `x-count-insert-fast` | `XF-count-insert`, fast `count-insert` |
| `x-dot-pair-fast` | `XF-dot-pair`, fast `dot-pair` |
| `x-dot-o-fast` | `XF-dot-o`, fast `dot-o` |
| `x-dot-cw-fast` | `XF-dot-cw`, fast `dot-cw` |
| `x-macro-insert-fast` | `XF-macro`, fast `macro-insert` |
| `x-jk-escape-fast` | `XF-jk`, fast `jk-escape` |
| `x-abbrev-space-fast` | `XF-abbrev`, fast `abbrev-space` |
| `x-tw-comment-fast` | `XF-tw-comment`, fast `tw-comment` |
| `x-creg-fast` | `XF-creg`, fast `creg` |
| `x-cw-fast` | `XF-cw`, fast `cw` |
| `x-ctrl-u-fast` | `XF-cu`, fast `ctrl-u` |
| `x-block-insert-fast` | `XF-block-I`, fast `block-insert` |
| `x-multicursor-alt-click-fast` | `XF-mc-alt`, fast `multicursor-alt-click` |
| `x-ctrlz-insert-session-fast` | `XF-ctrlz-session`, fast `ctrlz-insert-session` |
| `x-dot-bs-fast` | `XF-dot-bs`, fast `x-dot-bs` |
| `x-cw-dot-fast` | `XF-cw-dot`, fast `x-cw-dot` |
| `x-macro-pair-closed-fast` | `XF-macro-pair`, fast `x-macro-pair-closed` |
| `x-macro-ai-fast` | `XF-macro-ai`, fast `x-macro-ai` |
| `x-dot-pair-x-fast` | `XF-dot-pair-x`, fast `x-dot-pair-x` |
| `j-dot-cbs` | `J-dot-cbs` |
| `j-macro-cbs` | `J-macro-cbs` |
| `j-macro-pair-comment` | `J-macro-pair-comment` |
| `j-macro-todo-enter` | `J-macro-todo-enter` |
| `j-count-pair` | `J-count-pair` |
| `j-dot-del` | `J-dot-del` |
| `j-dot-bs-start` | `J-dot-bs-start` |
| `j-dot-enter-todo` | `J-dot-enter-todo` |
