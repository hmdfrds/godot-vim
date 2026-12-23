# What a replay types, and who types it

A replay is any typing in Insert mode that is not a key pressed live: `.`, a
count (`3A`), a macro, a mapping's right-hand side, `:normal`. The engine runs
it key by key. Some keys it asks Godot to type (`src/bridge/host_typing.rs`),
most others it types itself, and a few that only Godot could type stop the
replay. This list says which, by which rule, and which cases in `cases.jsonl`
hold it.

## Typed by Godot

Godot decides from the text the key lands on, so a repeat can differ from the
first time. Printable keys go through a key event pushed into the CodeEdit.
Ctrl+Backspace, Ctrl+Delete, Ctrl+Enter and Ctrl+Shift+Enter do too, as a copy
of the event their `ui_text_*` action is bound to now. The others call the
CodeEdit's own function.

| Key | What Godot decides | Cases |
|---|---|---|
| a printable character | plain typing | `dot-insert`, `macro-insert`, `dot-cw` |
| an opening bracket or quote | whether it gets a closer here: before a symbol, in a comment, in a string, after a word | `dot-pair`, `xv-macro-pair`, `xv-macro-pair-dot`, `j-macro-pair-comment`, `rp-dot-quote`, `rp-count-pair`, `ap-dot-pair-then-word`, `ap-dot-quote-after-word`, `ht-transport-t1` |
| a closer | whether it steps over the one there | `x-macro-pair-closed`, `x-dot-pair-x`, `rp-macro-brace-over` |
| Backspace (`backspace()`) | a pair, a level of a space indent, or one character | `x-dot-bs`, `rp-dot-bs-pair`, `rp-dot-bs-spaces`, `ht-transport-t2` |
| Tab (`do_indent()`) | a tab, or spaces to the next stop | `x-dot-tab`, `rp-dot-tab`, `rp-dot-tab-spaces` |
| Shift+Tab (`unindent_lines()`) | one level off the line | `rp-dot-stab` |
| a key typed over a selection made with Shift and an arrow | wraps, replaces or indents what is selected here (see below) | `mc-select-wrap`, `mc-select-over`, `mc-select-enter`, `mc-select-indent`, `rc-select-over` |
| Ctrl+Backspace, Ctrl+Delete | the word before or after the caret, by Godot's word rule | `mc-other-ctrl-bs`, `dot-other-ctrl-bs`, `mc-other-ctrl-del`, `dot-other-ctrl-del`, `j-dot-cbs`, `j-macro-cbs` |
| Ctrl+Enter, Ctrl+Shift+Enter | a new line below or above, the line itself whole | `mc-other-ctrl-enter`, `dot-other-ctrl-enter`, `mc-other-ctrl-s-enter` |
| Move Up, Move Down, Delete Line, Duplicate Selection, Duplicate Lines | the lines it acts on, found by the shortcut they have now | `mc-other-line-move`, `mc-other-line-delete`, `dot-other-line-delete`, `mc-other-line-duplicate` |

Before a key typed over a selection, the replay selects again:

| Replay | What it selects | Cases |
|---|---|---|
| a macro, inside one line | Shift+End to this line's end, Shift+Home to its first non-blank, Shift+Left and Shift+Right as many characters or to the line's end | `mc-over-s-end`, `mc-over-s-home-indent`, `mc-over-s-left`, `mc-over-s-right`, `mc-over-empty-line` |
| `.`, inside one line | forward from the cursor, as many characters or to the line's end, as `.` repeats a Visual operator | `dot-over-s-end`, `dot-over-s-home`, `dot-over-s-left`, `dot-over-s-right` |
| either, over several lines | as many lines, then the column the live selection ended in | `mc-over-s-down`, `dot-over-s-down`, `dot-over-s-up`, `mc-over-s-down-eof` |
| either, with Ctrl+Shift and an arrow | as many characters, not words | `mc-over-ctrl-s-left`, `mc-over-ctrl-s-right`, `dot-over-ctrl-s-left` |

## Typed by the engine, by Godot's rules

`src/bridge/godot_rules.rs` holds ports of the Godot functions.
`scripts/check-godot-rules.sh` fails when one of them changes.

| Key | Rule | Cases |
|---|---|---|
| Enter | `CodeEdit::_new_line`: the line's indent, a level more after a prefix such as `:`, none more in a comment, the closer of a pair on its own line | `x-dot-enter`, `x-macro-ai`, `xv-dot-enter-pair`, `xv-macro-enter-pair`, `rp-dot-enter-comment`, `in-closer-odd-indent` |
| `o`, `O` | the same function, for a line below or above | `dot-o` |
| Home | `TextEdit::_move_caret_to_line_start`: the indent first, then the first column | `rp-dot-home`, `mc-caret-home` |
| Left, Right | at a line's ends they go to the line above or below, as in `TextEdit::_move_caret_left`; the engine's `'whichwrap'` always holds `[` and `]` | `mc-caret-left`, `mc-caret-right`, `mc-caret-wrap-left`, `mc-caret-wrap-right` |

## Typed by the engine, by Vim's rules

| Key or text | Rule | Cases |
|---|---|---|
| Delete | the character after the caret; at a line's end it joins the next line | `j-dot-del`, `mc-other-del-eol`, `dot-other-del-eol` |
| Ctrl-W, Ctrl-U, Ctrl-T, Ctrl-D | Vim's commands, replayed as keys | `x-cw-dot`, `x-ct-dot` |
| Ctrl-R, Ctrl-A | the text is put in as it is, with no pairs | `x-creg-dot` |
| Up, Down, End | by text line, where Godot's go by wrapped row | `mc-caret-up`, `mc-caret-down`, `mc-caret-end` (no wrapped line) |
| Up, Down after typed text, Tab, Enter, a pair or an accept | the caret's column at that point, or the end of a shorter line | `mc-down-after-end`, `mc-up-after-end`, `mc-down-after-tab`, `mc-down-after-enter`, `mc-down-after-pair`, `mc-down-after-accept`, `mc-down-short-line` |
| Page Up, Page Down | Vim's page | none |
| Ctrl-Left, Ctrl-Right | Vim's words, which can stop at another column than Godot's | `mc-caret-ctrl-left`, `mc-caret-ctrl-right` (both rules agree there) |
| Shift and an arrow that only moved the caret in the end | as far as it went live | `mc-shift-move` |
| an accepted completion | its text, and the deletion of as many characters after the caret as it replaced live, up to the end of the line; never as Enter or Tab | `sf-tab-accept-dot`, `sf-tab-accept-count`, `comp-enter-dot`, `comp-replace-dot`, `comp-enter-macro`, `comp-replace-macro`, `rc-accept-merge`, `dbg-confirm-accept-dot` |
| an abbreviation and the key that ends it | as typed live, where the engine types them too | `cp-path2-timer` (live) |
| the key that breaks a line at `textwidth` | as typed live; an opening bracket there gets no closer | `tw-comment` (live) |
| lines Godot removed for a key routed to it (Cut, Delete Line), in `.` | as many whole lines, whatever column the caret is in; further right than live, the start of the line stays | `dot-cut-mid`, `dot-cut-mid-count`, `dot-line-delete-mid`, `dot-cut-last-line`, `dot-cut-mid-right` |

## Typed by nobody

| Key | Why | Cases |
|---|---|---|
| Join Lines | the Godot 4.5 API has no method for it | `mc-stop-join-lines` |
| Shift+Delete (Cut) | a replay leaves the clipboard alone | `mc-stop-cut`, `mc-stop-count`, `dot-stop-cut` |

The replay stops with `Replay stopped: <S-Del> needs the host`. The text typed
so far stays, Insert ends, and the rest of the keys and of a count is dropped. A
mapping or `:normal` skips the key and goes on; no case here holds that, the
engine's own tests do.

## Typed by the engine because Godot cannot

Godot types a replayed key only with one caret, in a focused and editable
editor with no input method composition open, and for a key that reached the
CodeEdit. Otherwise the engine types it, with these pairs: the single
characters Godot is set to pair, whatever the text around them, and never a
longer pair such as a shader's `/*` or GDScript's `"""`. It has no rule for
the four Ctrl keys and the line commands above: when Godot does not type one of
those, the replay stops with the message.

| Where | Cases |
|---|---|
| Replace mode (no pairs at all) | `dot-replace`, `ht-replace-dot` |
| several carets, Godot's or Vim's | `ht-carets-dot`, `multicursor-alt-click` |
| Visual-block insert | `block-insert` |
| everything, under `--profile engine-insert` | all |

## What a replay holds

- A macro keeps the arrows, Home, End, Page Up, Page Down, Ctrl-Left and
  Ctrl-Right Godot moved the caret with (`mc-caret-between`), also when the
  caret could not move (`mc-caret-unmoved`). A key that only moved the
  completion popup's row is left out (`mc-caret-popup`).
- After an arrow in Insert, `.` repeats only what was typed since, as in Vim
  (`x-dot-arrow`).
- Mouse clicks are in no macro (`mc-other-click`). Nor are keys routed to
  Godot (a shortcut the user assigned, an F-key, a Cmd key, a `:sethandler` or
  Passthrough key) and Ctrl+Z typed in Insert; no case holds that.
- No text of a replay or a mapping opens the completion popup
  (`comp-map-own-key`, `comp-map-timeout`, `cp-ctrl-a`).

A replay is one undo step (`ht-undo-dot-cw`, `ht-undo-macro`, `undo-norm`),
and so is a `:normal` over a range or under `:g` (`norm-append-range`,
`norm-global-undo`). An undo inside a replay takes back the replay's own
changes first (`undo-macro-u`, `undo-macro-g-minus`).
