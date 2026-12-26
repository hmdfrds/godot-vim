# GodotVim Reference

Complete reference for settings, commands, modes, motions, operators, text objects, registers, and configuration syntax. For a quick overview, see the [README](../README.md).

---

## Table of Contents

- [Modes](#modes)
- [Motions](#motions)
- [Operators](#operators)
- [Text Objects](#text-objects)
- [Registers and Macros](#registers-and-macros)
- [Search and Replace](#search-and-replace)
- [Marks and Jumps](#marks-and-jumps)
- [Insert Mode](#insert-mode)
- [Which Side Gets a Key](#which-side-gets-a-key)
- [Visual Block](#visual-block)
- [Several Cursors](#several-cursors)
- [Standard Ex Commands](#standard-ex-commands)
- [Undo Tree](#undo-tree)
- [Fold Commands](#fold-commands)
- [Vim Options (`:set`)](#vim-options-set)
- [Filetype Plugins](#filetype-plugins)
- [Settings](#settings)
- [Custom Commands](#custom-commands)
- [Preset Mappings](#preset-mappings)
- [.godot-vimrc Syntax](#godot-vimrc-syntax)
- [Panel Key Bindings (panelmap)](#panel-key-bindings-panelmap)
- [Security](#security)
- [Status Bar](#status-bar)
- [Line Numbers](#line-numbers)
- [Custom Cursor](#custom-cursor)

---

## Modes

| Mode | Entry | Cursor shape |
|------|-------|-------------|
| Normal | `Escape` | Block (white) |
| Insert | `i`, `a`, `o`, `O`, `c`, `s` | Beam (green) |
| Visual | `v` (char), `V` (line), `Ctrl-V` (block) | Block (orange) |
| Replace | `R` | Underline (red) |
| Command-line | `:`, `/`, `?` | Block (blinking) |
| Select | `gh` | Block (orange) |
| Operator-pending | `d`, `c`, `y`, `>`, etc. | Half block for `d`, `c`, `y` and the case operators, block otherwise; the hue rotates per operator |

---

## Motions

The full composable Vim grammar. Operators compose with motions and text objects, counts multiply, registers route output:

```
[count] [register] operator [count] motion/textobject
```

| Category | Keys |
|----------|------|
| Character | `h`, `j`, `k`, `l` |
| Word | `w`, `W`, `b`, `B`, `e`, `E`, `ge`, `gE` |
| Line | `0`, `^`, `$`, `g_`, `\|` |
| Screen line | `gj`, `gk`, `g0`, `g^`, `g$`, `gm`, `gM` (with Word Wrap on, `gj`, `gk`, `g0`, `g^` and `g$` still go by text line) |
| Document | `gg`, `G`, `{count}G`, `{n}%`, `go` (goto byte) |
| Find char | `f{c}`, `F{c}`, `t{c}`, `T{c}`, `;`, `,` |
| Search | `/`, `?`, `n`, `N`, `*`, `#`, `g*`, `g#`, `gn`, `gN` |
| Paragraph / Sentence | `{`, `}`, `(`, `)` |
| Brackets | `%`, `[(`, `])`, `[{`, `]}`, `[[`, `]]`, `[]`, `][` |
| Mark navigation | `]'`, `['` |
| Indent navigation | `[i`, `]i`, `[-`, `]-`, `[+`, `]+` |
| Changelist | `g;`, `g,` |
| Scroll | `Ctrl-D`, `Ctrl-U`, `Ctrl-F`, `Ctrl-B`, `Ctrl-E`, `Ctrl-Y` |
| Scroll position | `zz`, `zt`, `zb` |
| Screen position | `H`, `M`, `L` |

---

## Operators

| Key | Operation |
|-----|-----------|
| `d` | Delete |
| `c` | Change (delete + insert) |
| `y` | Yank (copy) |
| `>` | Indent |
| `<` | Outdent |
| `=` | Reindent |
| `gu` | Lowercase |
| `gU` | Uppercase |
| `g~` | Toggle case |
| `gq` | Format / wrap text |
| `gw` | Format / wrap text (keep cursor position) |
| `g?` | ROT13 encode |

---

## Text Objects

| Inner | Around | Object |
|-------|--------|--------|
| `iw` | `aw` | word |
| `iW` | `aW` | WORD |
| `is` | `as` | sentence |
| `ip` | `ap` | paragraph |
| `i"` | `a"` | double quotes |
| `i'` | `a'` | single quotes |
| `` i` `` | `` a` `` | backticks |
| `i(` / `i)` | `a(` / `a)` | parentheses |
| `i{` / `iB` | `a{` / `aB` | braces |
| `i[` | `a[` | brackets |
| `ie` | `ae` | entire buffer |
| `ii` | `ai` | indent level |
| `ib` | `ab` | any bracket, tightest enclosing `()`, `[]`, `{}`, `<>`; nearest pair as fallback |
| `iq` | `aq` | any quote (nearest `"`, `'`, `` ` ``) |
| `im` | `am` | symbol / identifier |

---

## Registers and Macros

**Named registers:** `"a`-`"z` (lowercase set, uppercase append).

**Numbered registers:** `"0` (last yank), `"1`-`"9` (delete history).

**Special registers:** `""` (unnamed), `"_` (black hole), `"+`/`"*` (system clipboard), `".` (last insert), `"%` (filename).

**Expression register:** `Ctrl-R =` in Insert/Command-line mode. Supports string literals, integer literals, `mode()`, and `nr2char(N)`. Complex VimL expressions are not supported.

**Macros:** `qa` to record into register `a`, `q` to stop, `@a` to replay, `@@` to repeat last.

**Dot repeat:** `.` replays the last edit (insert, operator, or command). `g.` repeats the last edit with intent (preserving cursor semantics for multi-cursor workflows).

---

## Search and Replace

- **Incremental search**: results highlight in real-time as you type `/pattern` or `?pattern`.
- **Live substitute match highlighting**: `:s/old/new/g` highlights match regions in yellow as you type the pattern, showing exactly what will be affected before Enter (`inccommand` setting). Note: highlights the match locations, not the replacement text.
- **Regex support**: Vim-compatible regex with all four magic modes.
- **Search commands**: `*`, `#`, `gn`, `gN`, `n`, `N`, `hlsearch`, `:noh`.

---

## Marks and Jumps

- **Local marks:** `'a`-`'z` (line), `` `a ``-`` `z `` (exact position).
- **Global marks:** `'A`-`'Z` (cross-buffer).
- **Special marks:** `''` (last jump), `'.` (last edit), `'^` (last insert).
- **Jump list:** `Ctrl-O` (older), `Ctrl-I` (newer).
- **Change list:** `g;` (older change), `g,` (newer change).
- **Last visual:** `gv` (reselect last visual selection).

---

## Insert Mode

### Who types

**Godot types Insert mode.** A key Vim does not use there goes to Godot's
script editor, which types it by its own rules: auto-indent, brackets, the
completion popup, Backspace, Tab, Home and Shift+arrow selection work as
without the plugin. GodotVim records what Godot typed, so `.`, counts and
macros repeat it, except the keys under [Known limits](#known-limits).

Vim's engine types these itself, with Godot's rules:

- Replace mode, several carets, and Visual-block insert;
- an abbreviation, and the key that ends it;
- the key that makes a comment line break at `textwidth`;
- text a Vim command puts in: `Ctrl-R`, `Ctrl-A`, `Ctrl-E`, `Ctrl-Y`,
  `Ctrl-V`, and a key `:sethandler` gives to Vim.

The engine follows **Auto Brace Complete** and Godot's list of pairs, turned
on or off at any time. It pairs only the single-character ones, such as `()`,
`[]`, `{}`, `""` and `''`: where it types, a shader's `/*` or GDScript's
`"""` stays open. In Replace mode nothing is paired.

**Repeats.** `.`, a count, a macro and a mapping type their keys again one at a
time, on the line the repeat is on:

| Key | In a repeat |
|---|---|
| characters, Backspace, Tab, Shift+Tab, Ctrl+Backspace, Ctrl+Delete, Ctrl+Enter, Ctrl+Shift+Enter, Move Up, Move Down, Delete Line, Duplicate Selection, Duplicate Lines | Godot types it, by the shortcut it has now |
| Enter, Shift+Enter, `o`, `O`, Home, Left, Right | the engine types it by Godot's rules |
| Delete, the other caret keys, Vim's Ctrl keys | the engine types it by Vim's rules: Up and Down go by text line, Page Up and Page Down by Vim's page |
| Join Lines, Cut (Shift+Delete), Convert Indent to Spaces, Convert Indent to Tabs, Shift+keypad 5 | nobody can type it, and the repeat stops |

A repeat that stops says `Replay stopped: <S-Del> needs the host` ("the host"
is Godot). The text typed so far stays, Insert ends, and the rest of the keys
and of a count is dropped. To finish, go back into Insert on that line and type
that key and the rest yourself. A mapping or `:normal` skips such a key and goes
on.

For a key typed over a Shift selection, the repeat selects again first. A macro
selects on its own line: Shift+End to the end, Shift+Home to the first
non-blank, Shift+Left and Shift+Right as many characters as before or as the
line has. `.` selects forward from the caret, also after Shift+Left or
Shift+Home, as Vim's `.` does after a Visual command. A selection over several
lines takes as many lines again.

An accepted completion is repeated as its text. A repeat is one undo step.

**Insert mappings.** Godot types the first key of a mapping such as
`inoremap jk <Esc>` at once. If the mapping completes, that text is taken
back; otherwise it stays.

**Input methods** are off in Normal, Visual, Select and Operator-pending, and
on in Insert, Replace and the command line.

### Known limits

- A macro leaves out the keys you gave to Godot: a key you assigned to a
  shortcut, a Passthrough Key and a `:sethandler ... host` key. It also leaves
  out F-keys, Cmd keys on macOS, and Ctrl+Z: `ifoo<C-z>bar` replays as
  `foobar`. The macro goes on without them. `.` does repeat the edit made by a
  key you gave to Godot.
  To find such a key, press it in Insert and run
  [`:vimdebug trace`](#when-a-key-does-the-wrong-thing): it is listed as `godot`,
  a recorded one as `godot types`. Ctrl+Z is an exception: it is listed as
  `godot types` too.
- `.` after a key like that cut or deleted whole lines takes as many whole
  lines. If the caret is further right than it was the first time, the start of
  its line stays and joins the next line.
- In a repeat, `Ctrl-Left` and `Ctrl-Right` go by Vim's words, which can stop
  at another column than Godot's. A selection made with Ctrl+Shift+Left or
  Ctrl+Shift+Right is repeated as a number of characters, not as words.
- In a macro, Ctrl+Home and Ctrl+End go as many lines up or down as when
  recorded, not to the start or end of the text.
- A selection made with Ctrl+Shift+Home, Ctrl+Shift+End, Shift+Page Up or
  Shift+Page Down is repeated over as many lines as when recorded.
- Caret Add Above and Caret Add Below (Ctrl+Shift+Up, Ctrl+Shift+Down) in Insert
  are not repeated: a macro and `.` type at the cursors there are when they run.
- Convert Indent to Spaces, Convert Indent to Tabs and Shift+keypad 5 stop a
  repeat, as Join Lines does.
- A word selected with Select Word Under Caret (Alt+G) is repeated as that
  number of characters, not as the word.
- After Skip Selection for Next Occurrence (Ctrl+Alt+D), a macro goes as many
  lines down as when recorded, not to the next occurrence of the word.
- Down or Up after End goes to the end of the line in a macro, as in Vim.
  Typed, it goes to the column End reached, as in Godot.
- `<C-o>dd` keeps the caret's column where Vim goes to the first non-blank.
  GodotVim has no `'startofline'`: `:set startofline` gives `E519: Option not
  supported`.

### Vim's keys

These keys are Vim's in Insert mode, with Esc, `Ctrl-[`, `Ctrl-C` and
Insert (which toggles Replace). They need exactly Ctrl: Ctrl+Shift+W or
Ctrl+Shift+V is Godot's.

| Key | Action |
|-----|--------|
| `Ctrl-R {reg}` | Insert contents of register (`=` register: string/int literals, `mode()`, `nr2char(N)` only) |
| `Ctrl-W` | Delete word before cursor |
| `Ctrl-U` | Delete to start of line |
| `Ctrl-O` | Execute one Normal-mode command, then return to Insert |
| `Ctrl-A` | Re-insert last inserted text |
| `Ctrl-@` | Insert the last inserted text and leave Insert. Godot reports Ctrl+Space as `Ctrl-@`, and Ctrl+Space is Godot's Completion Query, so this runs only once you remove Ctrl+Space from Completion Query in **Editor Settings > Shortcuts** |
| `Ctrl-T` | Increase indent of current line |
| `Ctrl-D` | Decrease indent of current line |
| `Ctrl-E` | Insert character from line below (with the completion popup visible: close the popup) |
| `Ctrl-Y` | Insert character from line above (with the completion popup visible: accept the candidate) |
| `Ctrl-V {char}` | Insert literal character / unicode codepoint |
| `Ctrl-G u` | Break undo sequence |
| `Ctrl-G U` | Don't break undo on next cursor movement |
| `Ctrl-X` | Vim's completion prefix, not Godot's Cut. Text typed after it goes in as usual, except an `s` right after it: that asks for spelling, as in Vim |
| `Ctrl-\ Ctrl-N` | Leave Insert as Esc does, without repeating a count |
| `Ctrl-N` | Next completion candidate, opening the popup if closed |
| `Ctrl-P` | Previous completion candidate, opening the popup if closed |
| `Ctrl-Space` | Open the completion popup, or query it again: Godot's Completion Query, in Insert, Replace and Virtual Replace, also when Code Complete Enabled is off |

A first `Ctrl-U` stops at the indent, and the next one goes on. `Ctrl-U` obeys
`'backspace'`; Backspace is Godot's and does not.

### The completion popup

The popup works as it does with the plugin off. It opens after **Code Complete
Delay** (Editor Settings > Text Editor > Completion) from the last character
you typed, if the caret is still on that line and you are still in Insert or
Replace mode. It never opens while you type when **Code Complete Enabled** is
off. Esc inside the delay opens nothing. Backspace does not start the delay,
as in Godot. `Ctrl-Space`, `Ctrl-N` and `Ctrl-P` open it at once.

While it is visible, Godot's own popup keys do what they do in Godot, and Vim
adds four:

| Key | While the popup is visible |
|-----|----------------------------|
| `Enter`, keypad `Enter`, `Tab` | Insert the highlighted row (Godot's Completion Accept). On Godot 4.5 to 4.6.1 these are Completion Replace instead |
| `Shift+Enter`, `Shift+Tab` | Insert the highlighted row and overwrite the rest of the word after the caret (Completion Replace). On Godot 4.5 to 4.6.1 these are Completion Accept |
| `Up`, `Down`, `PageUp`, `PageDown` | Move the highlight |
| `End` | Close the popup, then move to the end of the line |
| `Ctrl-Space` | Query again |
| `Ctrl-N`, `Ctrl-P` | Move the highlight, wrapping (Vim) |
| `Ctrl-Y` | Insert the highlighted row (Vim) |
| `Ctrl-E` | Close the popup, keeping what you typed and staying in Insert (Vim) |
| `Esc` | Close the popup **and** leave Insert, in one press |

Godot's keys come from **Editor Settings > Shortcuts** (`ui_text_completion_accept`,
`ui_text_completion_replace`, `ui_text_completion_query`, `ui_up`, `ui_down`,
`ui_page_up`, `ui_page_down`, `ui_text_caret_line_end`), read on every key
press, so a change there applies at once, with or without the plugin. To keep
Enter a newline and accept with Tab only, remove Enter and keypad Enter from
Completion Accept (on Godot 4.5 to 4.6.1, from Completion Replace). Add a key
there and it accepts. Enter and Tab act on a visible popup first, and
Ctrl+Space always does, so an Insert mapping of one of them does not fire
then; to let it fire, remove the key from Completion Accept, Completion
Replace or Completion Query.

The four Vim keys are `panelmap` rules on `editor.completion` you can change
([details](#panel-key-bindings-panelmap)), and a rule you write there wins over
Godot's shortcut for that key. `Esc` is deliberately not one; if you want the
first `Esc` to only close the popup and the second to leave Insert, that is one
line: `panelmap editor.completion <Esc> godotvim.completion.dismiss`.

When an Insert mapping waits for its next key, such as the `j` of
`inoremap jk <Esc>`, a popup key that continues the mapping goes to the
mapping. Any other popup key first inserts the waiting `j`, as `timeoutlen`
running out would, and then acts on the popup.

An `Enter` or `Tab` that accepts does not expand an abbreviation. `.`, a count
and a macro repeat the accepted text. If the accept replaced text after the
caret, they remove as many characters there, up to the end of the line, even
where the word is longer or shorter than the first one. This holds for a click
on a popup row too.

The popup opens for keys you type. Text a mapping, a macro, `.` or `Ctrl-A`
puts in does not open it, and closes one that is open. An abbreviation counts
as typing. A popup Godot's delay opens after Esc is closed.

---

## Which Side Gets a Key

In a script or shader editor each key goes to Vim, to Godot, or to neither.
GodotVim asks these in order, and the first that applies decides:

| | The key | Goes to |
|---|---|---|
| 1 | Vim is waiting for it: a register after `<C-r>`, an operator's motion, the rest of a mapping, or a save under way | Vim |
| 2 | The open completion popup uses it | the popup |
| 3 | A mapping of yours starts with it | Vim |
| 4 | [`:sethandler`](#sethandler) names it in this mode | the side it names |
| 5 | It is in **Passthrough Keys** | Godot |
| 6 | Completion Query (Ctrl+Space) in Insert or Replace | the popup |
| 7 | Shift+Enter in Insert | the same as Enter: Godot types it on 4.7 and later, Vim's engine on 4.5 and 4.6. Assigned to a shortcut by you: Godot |
| 8 | You assigned it to a shortcut in **Editor Settings > Shortcuts** | Godot |
| 9 | An F key, or a key with Meta | Godot |
| 10 | Vim uses it | Vim. With **Vim Keys Priority** off, Godot if Godot binds it too, except on the command line |
| 11 | None of the above, outside Insert and Replace, and it would type or edit text | nobody |
| 12 | Anything else, all other Insert typing included | Godot |

- Esc, Ctrl+C and Ctrl+[ skip 8, and Vim Keys Priority does not apply to
  them.
- The first key of an Insert mapping is the exception to 1 and 3: Godot types
  it at once, unless it is Enter.
- A popup key ends a mapping that is waiting for more keys.
- With the script editor floating in its own window, Godot's line operations
  (Move Up, Move Down, Delete Line, Duplicate Selection, Duplicate Lines, and
  Join Lines on 4.7 and later) run before a mapping of the same keys. Docked,
  the mapping wins.
- A change in Editor Settings > Shortcuts applies from the next key. Only the
  keys you add count as assigned: with Ctrl+X added to Select All, Ctrl+X
  selects all and Ctrl+A still increments.
- For 8 and 10, a built-in action counts where it acts in a script. One that
  runs a command (Undo, Copy, Select All) counts in every mode. One that types,
  deletes or moves the caret (New Line, Backspace, Caret Left) counts in Insert
  and Replace only: Ctrl+U added to Backspace deletes a character in Insert and
  still scrolls in Normal. One for lists, buttons, dialogs or the completion
  popup (`ui_down`, `ui_accept`, Completion Accept) does not count: `j` added
  to `ui_down` still goes down in Normal.
- Ctrl+H added to Backspace, and Ctrl+J, Ctrl+M or Shift+Enter added to New
  Line, do that in Vim's Insert mode already, so they stay with Vim.
- The first time a key both sides use is pressed, Output says which side got
  it and how to hand it to the other, once per project.

**To give a key to Godot**, add it to **Passthrough Keys** (Editor Settings >
Plugins > Godot Vim > Input), as in `<C-a>,<C-v>`. It applies in every mode of
the script editor, and works whatever vimrc is read.

### `:sethandler`

For one mode, or to keep a key for Vim, use `:sethandler` on the command line
or in a vimrc:

```vim
" Normal: Godot. Insert: Vim.
sethandler <C-a> n:host i:vim
" Every mode: Vim, so Ctrl+S does not save.
sethandler <C-s> a:vim
" Normal, Visual and Select: Godot.
sethandler <C-d> n-v:host
```

| Part | Values |
|---|---|
| key | one key in `<...>` form. `sethandler J n:host` and a line with no key give `E521: sethandler needs a key first` |
| modes | `n` Normal, `i` Insert, `v` Visual and Select, `x` Visual only, `s` Select only, `o` Operator-pending, `a` all. Join several with `-` |
| handler | `vim`, or `host` (also `ide`) for Godot |

It applies to keys you type, not to keys a mapping runs. A key given to Vim
never reaches Godot, even when Vim does nothing with it. That holds in a repeat
too: with `sethandler <C-BS> i:vim`, a macro that holds Ctrl+Backspace stops
there with a message. A key given to Godot in Insert is
[not recorded in a macro](#known-limits).

**Which vimrc is read matters here.** Only one is: the file in Config File
Path, else `res://.godot-vimrc`, else `user://.godot-vimrc`. A project
`res://.godot-vimrc` that is not disabled wins over yours, and the default
Sandbox refuses `sethandler` lines in it. In such a project use Passthrough
Keys, or set **Security > Project Vimrc** to `Trusted`, or to `Disabled` to
read `user://.godot-vimrc`, or name your own file in Config File Path.

### When a key does the wrong thing

`:vimdebug trace` prints the last 512 keys to Output, oldest first:

```
i engine, caret 19:0 -> 19:0
f godot types (typing), noted at v3, pull: GodotTyping, caret 19:0 -> 19:1
```

Each line has the key, where it went, whether it began a mapping, what
GodotVim found in the text afterwards, and the caret before and after, counted
from 0. `engine` is Vim, `godot` and `godot types` are Godot, `popup` and
`godot (popup row)` are the completion popup, and `swallowed` is nobody.
`:vimdebug trace clear` empties the list.

### When undo goes wrong

`:vimdebug godotundo` shows what Godot's undo and redo do to Vim's undo history,
and whether that comes from this session, the setting or the default:

| Command | Godot's undo and redo |
|---|---|
| `:vimdebug godotundo on` | move Vim's undo history. The default |
| `:vimdebug godotundo shadow` | are recorded as new changes, as in 2.0, and counted |
| `:vimdebug godotundo off` | are recorded as new changes, as in 2.0 |

The choice holds until you close the editor, and wins over the hidden Editor
Setting `plugins/GodotVim/debug/godot_undo` (`"off"`, `"shadow"` or `"on"`). That
one is stored per Godot minor version, in `editor_settings-4.X.tres`.

After the mode come counts for the current script. `off` counts nothing:

| Count | Godot's undo or redo |
|---|---|
| `label_hit` | reached the text of a change |
| `split_ok` | stopped inside a change, which was cut in two |
| `route_miss` | found no place in the history, and was recorded as a new change |
| `label_miss`, `label_wrong`, `split_miss` | the reason, for some of `route_miss` |
| `route_preattach` | went back past the text GodotVim first saw |

`label_unchecked` counts places GodotVim could not check against the text, and
`native_eligible` each `u` and `Ctrl-R` that Godot's own undo could have made.
Please put this line in a report about undo.

---

## Visual Block

Visual block mode (`Ctrl-V`) supports multi-line editing:

| Key | Action |
|-----|--------|
| `I` | Insert text at the beginning of each selected line |
| `A` | Append text at the end of each selected line |
| `c` / `s` | Change the selected block (delete + insert on each line) |
| `r{c}` | Replace every character in the block with `{c}` |
| `>` / `<` | Indent / outdent selected lines |
| `d` / `x` | Delete the block |
| `y` | Yank the block |
| `$` | Extend selection to end of each line (ragged block) |

---

## Several Cursors

Vim has one cursor. Here a command can run at several.

| Key / Command | Action |
|---------------|--------|
| `gb`, `<Leader>mn`, `:addnext` | Add a cursor at the next match of the word under the cursor, or of the Visual selection |
| `gB`, `<Leader>mN`, `:addprev` | Add one at the match before |
| `gs`, `:skipmatch` | Skip a match: drop the main cursor and add one at the next match. With one cursor, as `gb` |
| `Ctrl-Shift-L`, `<Leader>ma`, `:selectall` | Add a cursor at every match |
| `Ctrl-Shift-Down`, `:addcursor below` | Add a cursor on the line below |
| `Ctrl-Shift-Up`, `:addcursor above` | Add a cursor on the line above |
| `<Leader>mx`, `:cursorremove` | Remove the main cursor |
| `Alt`+click | Add a cursor there, or remove the one that is there |
| `Esc` in Normal, `:cursorcollapse` | Leave one cursor |

- The status bar shows how many there are: `NORMAL (2 cursors)`. It follows a
  click and Godot's own commands at once.
- Motions, operators, `.`, puts, Visual mode, mappings, macros and `:normal` work
  at each cursor. Each puts the text it yanked or deleted itself, so `yyp`
  copies every cursor's line below it. Text yanked with one cursor goes to all
  of them.
- Insert types at each cursor. `Esc` keeps them, and a second `Esc` leaves one.
- A plain click leaves one cursor. An `Alt`+click in Visual ends Visual first.
- Visual areas that meet become one, and one cursor is left: `v$` with two cursors
  on a line, then `d`.
- `u` and `Ctrl-R` put the cursors back. Godot's undo, such as Ctrl+Z, leaves one.
- A `:` command typed from Visual runs on the area of the first cursor only.
- Abbreviations do not expand with several cursors.

---

## Standard Ex Commands

In addition to the [Godot-specific commands](#custom-commands), the following standard Vim ex-commands are supported:

### The Command Line

- `:` from Visual opens the line with the range `'<,'>`. A count before `:` opens
  it with that many lines: `3:` gives `:.,.+2`.
- `Ctrl-U` takes the range off. A Visual mapping of a command that is not about
  the lines starts with `:<C-u>`.
- A command that takes no range, such as `:noh` or `:set`, gives `E481: No range
  allowed` with one.
- `Ctrl-B` goes to the start of the line, `Ctrl-E` to its end. `Tab` completes a
  command name, also after a range.
- `@:` repeats the last command line. In Visual it runs on the area.

### Substitution and Global

| Command | Description |
|---------|-------------|
| `:[range]s/pattern/replacement/[flags]` | Substitute within range |
| `:[range]g/pattern/cmd` | Execute cmd on matching lines |
| `:[range]v/pattern/cmd` | Execute cmd on non-matching lines |
| `:&`, `:&&` | Repeat last substitute (without / with flags) |

### Line Operations

| Command | Description |
|---------|-------------|
| `:[range]d [reg]` | Delete lines (optionally into register) |
| `:[range]y [reg]` | Yank lines (optionally into register) |
| `:[range]m {address}` | Move lines to address |
| `:[range]t {address}` / `:co` | Copy lines to address |
| `:[range]j` | Join lines |
| `:[range]sort [options]` | Sort lines |
| `:[range]put [reg]` | Put register contents after line |
| `:[range]retab` | Replace tabs with spaces (or vice versa) |
| `:[range]left [indent]` | Left-align lines |
| `:[range]right [width]` | Right-align lines |
| `:[range]center [width]` | Center lines |
| `:[range]norm {commands}` | Execute normal-mode commands on each line of the range, or once from the caret without one. A command left unfinished ends with it, so `:norm A;` is back in Normal mode. One undo step, also under `:g` |
| `:[range]!{cmd}` | Filter range through external command |

A script that ends in a line break has an empty line after it in Godot, and
these commands still count that line, which Vim does not have: `:$d` removes
only the final line break, `:$y` yanks the empty line, `:m$` moves below it,
and `:%norm` and `:g` run on it too.

### Information

| Command | Description |
|---------|-------------|
| `:reg [names]` | Display register contents |
| `:marks [args]` | List marks |
| `:jumps` | Show jump list |
| `:changes` | Show change list |
| `:messages` | Show message history |
| `:panelmap` | List every panel binding, every vimrc line that was rejected, and whether the panel preset is on ([details](#panel-key-bindings-panelmap)) |
| `:panelmap preset` | List the bindings `panelmap preset` adds, and whether it is on |
| `:panelmap {keys}` | Explain how one key resolves in the script editor |

### Undo

| Command | Description |
|---------|-------------|
| `:earlier {N}` / `:earlier {time}` | Go back in the undo tree by changes, time or file saves ([details](#undo-tree)) |
| `:later {N}` / `:later {time}` | Go forward in the undo tree |
| `:undolist` | List the branches of the undo tree, with the time of each one's last change |

### Buffers and Tabs

| Command | Description |
|---------|-------------|
| `:w` / `:write` | Save the tab with Godot's own Save (its File menu's Save, as Ctrl+S). `:w!`, `:w %` and `:save` do the same. `:w {path}` writes a copy elsewhere, subject to File Access Scope. |
| `:up` / `:update` | Save only when the tab has unsaved changes. |
| `:wa` / `:wall` | Godot's Save All, then name any tab still unsaved. |
| `:q` / `:quit` | Close the tab with Godot's Close. Refuses on unsaved changes (`E37`). `:q!` discards them first: a script or shader gets its file's text back, a text file closes unsaved. It refuses in a built-in script or shader with unsaved changes, and in a script with no file that has unsaved changes. |
| `:wq` / `:x` / `ZZ` | Save the tab if it has unsaved changes, then close it. On a tab with none they only close: Vim's `:wq` always writes, GodotVim's acts like `:x`. |
| `:close` / `<C-w>c` / `<C-w>q` | Close the tab, as `:q`. |
| `:e {path}` / `:edit` | Open a file. `:e!` on the file already open reloads it from disk, discarding changes, as one undo step: `u` brings them back. |
| `:qa` / `:qall` | Close the current tab, as `:q`; it does not close every tab. `:qa!` and `:wqa` also act on the current tab only. |
| `:bn` / `:bnext` | Next buffer |
| `:bp` / `:bprev` | Previous buffer |
| `:b {number}` | Switch to buffer by number |
| `:bf` / `:bfirst` | First buffer |
| `:bl` / `:blast` | Last buffer |
| `:ls` / `:buffers` | List open buffers |
| `:tabnew {path}` | Open file in new tab |
| `:tabn` / `:tabnext` | Next tab |
| `:tabp` / `:tabprev` | Previous tab |
| `:tabc` / `:tabclose` / `:bd` | Close tab, as `:q` (with `!`, as `:q!`) |

The save and close commands act on the editor you typed them in: a script,
a shader or a text file, through that editor's own File menu. Godot's save
settings apply, so with Convert Indent on Save or the Trim settings (Editor
Settings > Text Editor > Behavior > Files) `:w` may reindent or trim the
file, and the written message counts the text as saved. A `:w` in a built-in
script saves its scene, and Godot then saves every open script with unsaved
changes; the message names each other file it wrote. When Godot does not
save, nothing is reported written: the message starts with `not written:`
and gives the reason. A script with no file yet gives `E32: No file name`,
and an editor no File menu of Godot's saves, such as an addon's, gives
`E382`. `:w {path}` with a filesystem path (not `res://` or `user://`)
still writes that editor's text there.

Writes, closes and tab switches run in the order typed, one per frame, after
the key that asked for them: `:w | bn` saves this tab, then switches, and
`:w | q!` writes before it discards. Text changed after a `:w` by the same
key, mapping or frame is saved with it, and the message ends with
`(includes later edits from the same command)`. A failed save drops the
rest of its `|` line. While Godot saves or closes, keys are ignored.

### Configuration and Misc

| Command | Description |
|---------|-------------|
| `:set {option}[={value}]` | Set a Vim option |
| `:setlocal {option}[={value}]` | Set an option for the current script only (see [Filetype Plugins](#filetype-plugins)) |
| `:echo {expr}` | Echo expression |
| `:!{cmd}` | Execute shell command (when enabled) |
| `:actionlist [filter]` | List available Godot editor actions |
| `:mkvimrc` | Write a starter `res://.godot-vimrc`: header, `let mapleader`, `set timeoutlen`, a commented-out `" panelmap preset`, and all 20 presets commented out. Refuses if the file exists; `:mkvimrc!` overwrites. |
| `:source` | Re-read the active `.godot-vimrc` from disk. There is no file watcher, so this is how a hand edit takes effect. Save the file first if it is open in the script editor. `:source $MYVIMRC` does the same. With Project Vimrc `Disabled` the active file is `user://.godot-vimrc`, and with none there it gives `E484: Can't open file user://.godot-vimrc`. |
| `:source {file}` | Source another file on top of your config, as in Vim. `~` is your home folder and `%` the current script (a text file such as a `.json` has no script and gives `E499`). The file follows **File Access Scope** like `:e`, and a project file (under `res://` or inside the project folder) follows **Security > Project Vimrc** like `res://.godot-vimrc`. `panelmap` lines are read only from the active config, and the status bar says how many were ignored. `:source! {file}` and a bare `:[range]source` give `E319`; `:source!` with no file gives `E471`, and a range together with a file gives `E481: No range allowed`. |

---

## Undo Tree

Undo, redo, and time-based navigation.

| Key / Command | Action |
|---------------|--------|
| `u` | Undo |
| `Ctrl-R` | Redo |
| `g-` | Go to the text before, over all branches; `{count}g-` for N changes |
| `g+` | Go to the text after, over all branches; `{count}g+` for N changes |
| `:undo {N}` | Go to the text after change N, on any branch; `:undo 0` to the original text |
| `:earlier {N}` | Go back N changes, as `g-` |
| `:earlier {N}s` / `{N}m` / `{N}h` | Go back by time (seconds, minutes, hours) |
| `:earlier {N}f` | Go back N file saves: Ctrl+S, Save All, autosave, `:w`, and a tab saved while another was current each count; reloads, `:q!` and `:e!` do not. With no save that far back, go to the original text |
| `:later {N}` | Go forward N changes, as `g+` |
| `:later {N}s` / `{N}m` / `{N}h` | Go forward by time |
| `:later {N}f` | Go forward N file saves |
| `:undolist` | List the branches: the number of each one's last change, how many changes lead to it, and its time of day |
| `:undotree` | Draw the undo tree |

- After `g-`, `g+`, `:undo {N}`, `:earlier` or `:later`, `u` and `Ctrl-R` stay
  on the branch you are on.
- The message names the change you are at: `2 changes; before #1`.
- Times are those of this session. As in Vim, `:earlier 10s` counts back from
  your last change, or from the last one undone, and goes to the change closest
  to that time.
- A session that goes past midnight counts on: `:undolist` shows five past
  midnight as `24:05:00`.

### Godot's undo

Ctrl+Z, Ctrl+Shift+Z, and Undo and Redo in Godot's Edit menu move the same undo
tree. `u` and `Ctrl-R` go on from the text they leave.

- In Visual, Godot's undo ends Visual. An operator, count or register that is
  waiting is dropped.
- In Insert, Ctrl+Z is part of the Insert you are typing: one `u` after `Esc`
  goes to the text before it. After Insert `Ctrl-O`, Edit > Undo moves the tree
  and Insert goes on.
- A macro or a `.` is one step for Godot too.
- Godot can undo a part of one Vim change, such as one key typed in Replace mode.
  The change is then in two parts: `u` goes before both, `Ctrl-R` gives the part
  Godot kept, and a second `Ctrl-R` the rest. The whole change stays in
  `:undolist` as a branch of its own.
- With several cursors, one is left.
- The tab reads saved when Godot's undo, `u` or `Ctrl-R` comes back to the change
  that was saved.

Known limits:

- Some of Godot's undos are recorded as a new change, so `u` takes them back:
  one from the menu while the command line is open or a mapping waits for its
  next key, one that stops inside changes joined with `:undojoin`, one that stops
  on a text no Vim change ever had, and one that goes back past the text
  GodotVim first saw, as after you turned the plugin on in an open script.
- A click in Replace mode starts no new step for `u`, where Vim starts one. So
  Ctrl+Z takes back only what you typed after the click, and `u` all of it.
- After going back and forth with Ctrl+Z and Ctrl+Shift+Z inside one change,
  `Ctrl-R` can stop before the end of it. `g-`, pressed once or twice, brings
  the whole change back. So does Ctrl+Shift+Z, if you press it instead of
  `Ctrl-R`.
- `undolevels` is 10,000. With `:set undolevels=-1`, too, `u` cannot bring back
  changes older than about the last 10,000.

To get the undo of 2.0 back, see
[`:vimdebug godotundo`](#when-undo-goes-wrong).

---

## Fold Commands

| Key | Action |
|-----|--------|
| `zo` | Open fold under cursor |
| `zc` | Close fold under cursor |
| `za` | Toggle fold under cursor |
| `zM` | Close all folds in buffer |
| `zR` | Open all folds in buffer |

The folds are Godot's, such as indented blocks and `#region`.

- A search, a mark, `G`, `{n}%` or `b` that lands inside a closed fold opens
  it, also from a mapping. Vim leaves the fold closed after a
  mapping, but Godot cannot show a caret inside one.
- `j`, `k`, `Ctrl-D` and `Ctrl-U` count a closed fold as one line, and `o` on
  one opens a line below it.
- An operator with `j` or `k` takes a closed fold whole at either end, as in
  Vim: `dj` from the line above, `dk` from the header. Its count includes the
  hidden lines, so `d2j` from the line above takes no more than `dj`.
- The header of a closed fold is ordinary text, as Godot draws it, where Vim
  takes the whole fold. `w` and `e` walk its words and then go to the line after
  the fold. An operator with `w`, `W`, `e` or `E` stops at the header's end.
- `dd`, `yy`, `cc`, `>>` and Visual lines count lines of text there, hidden ones
  too: `dd` takes the header, `2dd` the header and the first hidden line.
- `J` and `gJ` on the header do nothing.

---

## Vim Options (`:set`)

The following Vim options are supported via `:set`, `:setlocal`, and `.godot-vimrc`. `:set` changes the global value and the current script's own value; `:setlocal` changes only the current script's, which it keeps when you switch scripts and come back. In a `.godot-vimrc`, which no script is open for, `:setlocal` acts like `:set`.

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `ignorecase` / `ic` | `bool` | `false` | Case-insensitive search |
| `smartcase` / `scs` | `bool` | `false` | Override `ignorecase` when pattern has uppercase |
| `wrapscan` / `ws` | `bool` | `true` | Searches wrap around end of file |
| `hlsearch` / `hls` | `bool` | `true` | Highlight all search matches |
| `incsearch` / `is` | `bool` | `true` | Incremental search |
| `expandtab` / `et` | `bool` | (from Godot) | Use spaces instead of tabs. Follows Godot, see below |
| `tabstop` / `ts` | `int` | (from Godot) | Number of spaces a tab counts for. Follows Godot, see below |
| `shiftwidth` / `sw` | `int` | (from Godot) | Number of spaces for indent. Follows Godot, see below |
| `scrolloff` / `so` | `int` | `5` | Minimum lines above/below cursor, also for `zt`, `zb` and in Visual mode. A mouse drag ignores it, and after `Ctrl-D`, `Ctrl-U` and the other scroll keys the caret can stay on the top line |
| `textwidth` / `tw` | `int` | `0` | Width at which typing in Insert mode breaks lines, when `formatoptions` allows it (`t` for text, `c` for comments). The break happens when you type a non-blank character past this display column (a tab counts as `tabstop` columns, a wide character as 2), at the last blank before the cursor. `0` never breaks while typing; `gq` then formats at 79. Seeded from the **Textwidth** setting; changing that setting later wins over an earlier `:set tw` or `:setlocal tw` in every script, and unrelated Editor Settings changes leave it alone. A script's filetype plugin decides what may wrap: in GDScript only comments do, see [Filetype Plugins](#filetype-plugins). `wrapmargin` is not supported. |
| `formatoptions` / `fo` | `string` | `tcqj` | Vim's flags for automatic formatting. `t` wraps text and `c` wraps comments (inserting the comment leader) at `textwidth`, `q` lets `gq` format comments, `l` leaves lines that were already long when the insert started. Also acted on: `w`, `2`, `v`, `b`, `1`, `p`; `M` and `B` by `gq` only. Accepted but without effect yet: `r`, `o`, `/`, `a`, `n`, `m`, `]`, `j`. An unknown letter is refused with `E539`. Takes `+=`, `-=` and `^=`, one flag at a time: `:set fo-=t`. Set per script by the filetype plugins. |
| `comments` / `com` | `string` | `s1:/*,mb:*,ex:*/,://,b:#,:%,:XCOMM,n:>,fb:-` | Vim's comment leaders, used by `c` and `q` in `formatoptions` and by `gq`. Same syntax as Vim (`b:#`, `s1:/*,mb:*,ex:*/`). Takes `+=`, `-=` and `^=` on whole items. Set per script by the filetype plugins. |
| `commentstring` / `cms` | `string` | `// %s` | Comment template. Set per script from Godot's comment delimiters (`# %s` in GDScript, `// %s` in shaders and C#) and by the filetype plugins, so a vimrc `set commentstring` reaches only scripts with neither; `:setlocal commentstring` overrides it in one script. |
| `timeoutlen` / `tm` | `int` | `1000` | Mapping timeout in milliseconds |
| `number` / `nu` | `bool` | (from **Line Number Mode**) | Show line numbers. Kept per editor, see [Line Numbers](#line-numbers). |
| `relativenumber` / `rnu` | `bool` | (from **Line Number Mode**) | Show relative line numbers. Kept per editor, see [Line Numbers](#line-numbers). |
| `inccommand` / `icm` | `string` | `nosplit` | Highlight substitute match regions as you type |
| `clipboard` | `string` | `""` | Clipboard integration |
| `iskeyword` / `isk` | `string` | (default) | Characters considered part of a word |
| `whichwrap` / `ww` | `string` | `b,s,[,]` | Keys that wrap across lines. The `[` and `]` flags are always on, because in Insert mode Godot's Left and Right always wrap, and no `:set` turns them off |
| `virtualedit` / `ve` | `string` | `""` | Allow cursor beyond end of line |
| `selection` / `sel` | `string` | `inclusive` | Visual selection behavior |

**`expandtab`, `shiftwidth` and `tabstop` follow Godot.** Before every key
they take the script editor's values: **Editor Settings > Text Editor >
Behavior > Indent**, or **Edit > Indentation** (Convert Indent and the
like). A `:set` or `:setlocal` that gives one of them another value is put
back at the end of that key, with one message: `'shiftwidth' follows Godot:
Editor Settings > Text Editor > Behavior > Indent, or Edit > Indentation`.
If the same key already changed text with the refused value, as a mapping
`nnoremap Q :set sw=2<CR>>>` does, the message says so and `u` undoes it.
Setting the value Godot already has is silent. In a vimrc, each `et`, `sw`
or `ts` that differs from Godot is named in Output
(`user://.godot-vimrc:3: 'sw' ignored: Godot sets indentation (...)`) and
counted in the status bar, once per file content in each project; the rest
of the line still applies.

**`softtabstop`, `smarttab`, `autoindent`, `smartindent` and `cindent` have no
effect**, because Godot types Tab, Backspace and Enter. A `:set` of one
answers `Owned by the editor, not set: 'softtabstop'` and changes nothing. In
a vimrc it is named in Output once, and the rest of the line applies. Use
Godot's own settings instead, such as **Editor Settings > Text Editor >
Behavior > Indent > Auto Indent**.

---

## Filetype Plugins

Vim gives each language its own formatting through filetype plugins: when a
buffer gets its filetype, a plugin runs a few `:setlocal` lines. GodotVim
does the same each time a script editor tab first gets the Vim cursor.

### Detection

The filetype comes from what Godot says about the editor, in this order:

1. The script's class, for script tabs: `GDScript` (files and built-in
   scripts in a scene) is `gdscript`, `CSharpScript` is `cs`.
2. The syntax highlighter Godot picked for the file, which you can change
   from the script editor's **Syntax Highlighter** menu: GDScript,
   GDShader (`gdshader`), JSON (`json`), Markdown (`markdown`) and
   ConfigFile (`cfg`). Godot gives **Plain Text** to every text file it has
   no highlighter for, so for Plain Text the file's extension decides, read
   from the script list: `.txt` is `text`, `.yml` and `.yaml` are `yaml`,
   `.xml` is `xml`, `.toml` is `toml` (and `.json`, `.md` and `.cfg` keep
   their own filetype if you switched them to Plain Text). Any other
   extension, such as `.log`, has no filetype, as in Vim. So does a file
   whose entry the script list does not show: one hidden by the script
   list's filter when its tab first gets the cursor, or a new file not yet
   saved. Once a tab's path has been read, a later visit that cannot read
   it (because the filter now hides the file) keeps the filetype from the
   earlier path, so the plugin and your `:setlocal` changes stay.
3. The comment delimiters: `#` means `gdscript`. Anything else gives no
   filetype, and no plugin runs.

The detected name is also what filetype-specific mappings match.

### What each plugin sets

Every line is transcribed from Vim 9.1's runtime ftplugin of the same name,
limited to the options GodotVim formats with. No plugin turns on `r` or `o`.
Indent is not touched: it always follows the script editor.

| Filetype | Lines | Source |
|----------|-------|--------|
| `gdscript` | `setlocal commentstring=#\ %s comments=b:##,b:# formatoptions-=t formatoptions+=cql` | `gdscript.vim` for `commentstring`; `comments` and `formatoptions` deviate, see below |
| `gdshader` | `setlocal comments=sO:*\ -,mO:*\ \ ,exO:*/,s1:/*,mb:*,ex:*/,:// commentstring=//\ %s formatoptions-=t formatoptions+=cql` | `gdshader.vim`; `formatoptions` as in `c.vim` without `r` and `o` |
| `json` | `setlocal formatoptions-=t comments= commentstring=` | `json.vim` |
| `markdown` | `setlocal comments=fb:*,fb:-,fb:+,n:> commentstring=<!--\ %s\ --> formatoptions+=tcqln formatoptions-=r formatoptions-=o` | `markdown.vim` (`n` has no effect yet) |
| `text` | `setlocal comments=fb:-,fb:*,n:> commentstring=` | `text.vim` |
| `cs` | `setlocal formatoptions-=t formatoptions+=cql comments=sO:*\ -,mO:*\ \ ,exO:*/,s1:/*,mb:*,ex:*/,:///,:// commentstring=//\ %s` | `cs.vim` without `r` and `o` |
| `cfg` | `setlocal commentstring=#\ %s formatoptions-=t formatoptions+=cql` | `cfg.vim` without `r` and `o` |
| `yaml` | `setlocal comments=:# commentstring=#\ %s formatoptions-=t formatoptions+=cql` | `yaml.vim` without `r`, `o` and `expandtab` |
| `xml` | `setlocal commentstring=<!--\ %s\ --> comments=s:<!--,e:--> formatoptions-=t formatoptions+=cql` | `xml.vim` without `r` and `o` |
| `toml` | `setlocal commentstring=#\ %s comments=:#` | `toml.vim` |
| anything else | nothing | |

With the default `textwidth=0` none of this wraps anything. Set a width (the
**Textwidth** setting, or `:set tw=100`) and:

- **GDScript, shader and C# code never wraps; comments do.** A `#`, `##`,
  `//` or `///` comment line breaks at the last blank before the width,
  and the new line starts with the same indent and leader, so the script
  still parses. A trailing comment after code (`x = 1  # note`) counts as
  code.
- **JSON, `.cfg`, YAML and XML values never wrap**; `#` comments in
  `.cfg` and YAML files do. A break inside a quoted `.cfg` value would
  make it a multi-line string, and one inside a YAML value breaks the file.
- **Markdown and `.txt` files wrap as prose**, as in Vim. So do TOML
  files, whose `toml.vim` keeps `t`: `:setlocal fo-=t` stops it in one
  file. A file with no filetype (`.log`, or anything detection cannot
  place) keeps the global `formatoptions`, which has `t`, as in Vim.

**GDScript deviates from Vim on purpose.** Vim's `gdscript.vim`, like
`python.vim`, leaves `formatoptions` alone, so `t` wraps code as you type.
In GDScript a newline ends the statement, so a break outside brackets is a
parse error or silently changes what the line means. GodotVim drops `t` and
adds `c`, `q` and `l`, as `c.vim` does for C. `comments` is `b:##,b:#`
rather than Python's `b:#,fb:-`: `##` doc comments continue with `##`, and
without `fb:-` a code line that starts with `- ` (a continued expression)
is not mistaken for a list item and wrapped. A `# ` line inside a
multi-line string still counts as a comment.

### Changing it

- `:setlocal fo+=t` lets code wrap in the current script, the Vim way. It
  can break GDScript.
- `:set fo-=t` or `:set comments^=b:##` work as in Vim. At startup a
  `.godot-vimrc` sets the global value, which the plugins then adjust per
  script, as `setlocal` in an ftplugin overrides your vimrc in Vim.
  Sourcing the vimrc again (`:source`, or saving key mappings) also writes
  its options into the current script, as Vim's `:source` does, and the
  plugin does not run again for it: a vimrc `set fo+=t` sourced then lets
  code wrap in that script until `:setlocal fo-=t`.
- A plugin runs once per script. A `:setlocal` you make afterwards stays
  when you switch scripts and come back. If the script's filetype changes
  (you pick another syntax highlighter), the old plugin is undone first,
  each option it set going back to the global value, like Vim's
  `setlocal fo<`.
- **Turning plugins off:** the **Filetype Plugin** setting, or
  `filetype plugin off` in a `.godot-vimrc` (`filetype plugin on` turns
  them back on; `filetype off` stops detection altogether). Whichever you
  changed last wins; turning the setting on also turns detection back on,
  as `filetype plugin on` does. The current script follows at once and
  other scripts the next time you switch to them, their plugin undone. The
  `commentstring` from Godot's delimiters is set either way.

---

## Settings

All settings are in **Editor > Editor Settings > Plugins > Godot Vim**, shown when **Advanced Settings** is on.

> **Note:** Indent settings (tab size, spaces vs tabs) are read from Godot's CodeEdit, not GodotVim, and `:set` cannot change them (see [Vim Options](#vim-options-set)). Configure them in **Editor > Editor Settings > Text Editor > Behavior > Indent**.

### General

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Enabled | `plugins/GodotVim/enabled` | `bool` | `true` | **Master switch**: global, per-user editor setting (stored in `editor_settings-*.tres`, not `project.godot`). When `false` the plugin is inert: no keybindings, overlays, input handling, input signal handlers, filesystem-prompt interception, or `.godot-vimrc` sourcing occur. What remains connected while inert: the settings listener (so re-enable is observed), two idle one-shot timers (the mapping timer and the panel timer) whose connections persist but never fire while input is off, filesystem Callables (plain data), the process-global panic hook, and the always-loaded native extension. To disable only one project, turn off the plugin in that project's **Project Settings → Plugins** (writes `project.godot`). |
| Log Level | `plugins/GodotVim/log_level` | `enum` | `Off` | `Off`, `Error`, `Warn`, `Info`, `Debug`, `Trace`. |

### Editor

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Scrolloff | `plugins/GodotVim/editor/scrolloff` | `int` | `5` | Minimum lines above/below cursor (0-20). |
| Textwidth | `plugins/GodotVim/editor/textwidth` | `int` | `0` | Vim `textwidth`, 0 to 200: the width at which typing breaks lines where `formatoptions` allows it. In GDScript and shaders only comments wrap, JSON never does (see [Filetype Plugins](#filetype-plugins)). `0` never breaks; `gq` formats at 79 when it is `0`. Shown as **Textwidth** under **Godot Vim > Editor**; filter for `textwidth` to find it. |
| Filetype Plugin | `plugins/GodotVim/editor/filetype_plugin` | `bool` | `true` | Vim's `filetype plugin on`: run the [filetype plugins](#filetype-plugins), and turn detection back on after a vimrc `filetype off`. Off is `filetype plugin off`. A change here wins over the vimrc line until the vimrc is sourced again. |
| Clipboard Enabled | `plugins/GodotVim/editor/clipboard_enabled` | `bool` | `false` | Sync Vim registers with system clipboard. A block (`Ctrl-V`) is then pasted as plain text. |
| Ignorecase | `plugins/GodotVim/editor/ignorecase` | `bool` | `false` | Case-insensitive search. |
| Smartcase | `plugins/GodotVim/editor/smartcase` | `bool` | `false` | Uppercase in pattern overrides Ignorecase. |
| Line Number Mode | `plugins/GodotVim/editor/line_number_mode` | `enum` | `Hybrid` | `None`, `Absolute`, `Relative`, `Hybrid`. Every editor's starting `number` and `relativenumber`; a change resets every editor ([details](#line-numbers)). |
| Inccommand | `plugins/GodotVim/editor/inccommand` | `enum` | `nosplit` | Live `:s` preview. `nosplit` = enabled, `off` = disabled. |
| Highlight Yank Duration | `plugins/GodotVim/editor/highlight_yank_duration` | `int` | `150` | Yank highlight duration in ms, 0 to 5000 (0 = disabled). |

### Cursor

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Enabled | `plugins/GodotVim/cursor/enabled` | `bool` | `true` | Custom cursor overlay (disable for native caret). **NOT the master toggle, see General → Enabled.** |
| Lerp Speed | `plugins/GodotVim/cursor/lerp_speed` | `float` | `25.0` | Cursor glide speed, on a log-scaled slider from 1 to 500. Higher is snappier; 500 settles within one 60 Hz frame. Values above 500 can be typed in but are not perceptibly faster. |
| Underline Height | `plugins/GodotVim/cursor/underline_height` | `float` | `4.0` | Replace-mode underline height in pixels. |
| Normal Mode Color | `plugins/GodotVim/cursor/normal_mode_color` | `Color` | `#FFFFFF` | Cursor color in Normal mode. |
| Insert Mode Color | `plugins/GodotVim/cursor/insert_mode_color` | `Color` | `#55FF7F` | Cursor color in Insert mode. |
| Visual Mode Color | `plugins/GodotVim/cursor/visual_mode_color` | `Color` | `#FFB855` | Cursor color in Visual mode. |
| Replace Mode Color | `plugins/GodotVim/cursor/replace_mode_color` | `Color` | `#FF333399` | Cursor color in Replace mode. |
| Operator Mode Color | `plugins/GodotVim/cursor/operator_mode_color` | `Color` | `#FFB855` | Cursor color in Operator-pending mode. |
| Command Mode Color | `plugins/GodotVim/cursor/command_mode_color` | `Color` | `#FFFFFF` | Cursor color in Command-line mode. |

Glide time to settle, in ms (`ln(2 * distance) / speed`):

| speed | one line (20 px) | half screen (500 px) | full screen (2000 px) |
|-------|-----|-----|-----|
| 1 | 3689 | 6908 | 8294 |
| 25 (default) | 148 | 276 | 332 |
| 100 | 37 | 69 | 83 |
| 500 | 7 | 14 | 17 |

The animation is exponential decay, so it is frame-rate independent in wall
clock: 500 takes the same 17 ms at 60, 144 and 240 Hz. Only the cursor's own
motion is animated. Scrolling, folding and resizing translate it in the same
frame, so it never trails the text it sits on.

> **Note:** Line highlighting, cursor blink, and beam width are controlled by Godot's native settings under `text_editor/appearance/caret/`.

### Mapping

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Timeoutlen | `plugins/GodotVim/mapping/timeoutlen` | `int` | `1000` | Timeout for ambiguous mappings in ms. |
| Config File Path | `plugins/GodotVim/mapping/config_file_path` | `string` | `""` | Path to `.godot-vimrc`. Empty = auto-resolve. |

### Input

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Passthrough Keys | `plugins/GodotVim/input/passthrough_keys` | `string` | `""` | Comma-separated keys the script editor hands to Godot instead of Vim, in every mode (e.g. `<C-v>,<C-a>`). A mapping of the key and a `:sethandler` line win over it. Docks never check it. |
| Vim Keys Priority | `plugins/GodotVim/input/vim_keys_priority` | `bool` | `true` | In the script editor, a key Vim acts on goes to Vim even when Godot binds it too. Off, such a key goes to Godot (Ctrl+A selects all instead of incrementing), except on the command line. Enter, Space, Tab and Backspace keep their Vim meaning outside Insert. A key you map, a shortcut you assign in Editor Settings, and Esc, Ctrl+C and Ctrl+[ are not affected. See [Which Side Gets a Key](#which-side-gets-a-key). |
| Back As Escape | `plugins/GodotVim/input/back_as_escape` | `bool` | `true` | Android only, and listed only there: in the script editor the Back key and gesture back act as Esc. Off, Back does what the Android editor does with it. |

Godot builds the settings tree from the key path, so these render under
**Input**, not under **Mapping** where Passthrough Keys' two former
neighbours sit.

### Security

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Shell Execution | `plugins/GodotVim/security/shell_execution` | `enum` | `Disabled` | Allow `:!` commands. |
| File Access Scope | `plugins/GodotVim/security/file_access_scope` | `enum` | `Project Only` | Restrict file ops to `res://` and `user://`. |
| Project Vimrc | `plugins/GodotVim/security/project_vimrc` | `enum` | `Sandbox` | `Disabled`, `Sandbox`, `Trusted`. `Disabled` skips `res://.godot-vimrc` and reads `user://.godot-vimrc` instead. |

A project cannot change these three or Config File Path: see [Security](#security).

### Status Bar Colors

All configurable in **Editor > Editor Settings > Plugins > Godot Vim > Status Bar**:

| Setting | Key | Type | Default | Description |
|---------|-----|------|---------|-------------|
| Normal BG | `plugins/GodotVim/status_bar/normal_bg` | `Color` | `rgb(0.5, 0.6, 0.8)` | Background in Normal mode. |
| Insert BG | `plugins/GodotVim/status_bar/insert_bg` | `Color` | `rgb(0.6, 0.8, 0.5)` | Background in Insert mode. |
| Visual BG | `plugins/GodotVim/status_bar/visual_bg` | `Color` | `rgb(0.8, 0.5, 0.5)` | Background in Visual mode. |
| Replace BG | `plugins/GodotVim/status_bar/replace_bg` | `Color` | `rgb(0.9, 0.6, 0.3)` | Background in Replace mode. |
| Command BG | `plugins/GodotVim/status_bar/command_bg` | `Color` | `rgb(0.157, 0.173, 0.204)` | Background in Command-line mode. |
| Recording BG | `plugins/GodotVim/status_bar/recording_bg` | `Color` | `rgb(0.9, 0.2, 0.2)` | Background while recording a macro. |
| Text FG | `plugins/GodotVim/status_bar/text_fg` | `Color` | `#FFFFFF` | Foreground text color. |
| Error FG | `plugins/GodotVim/status_bar/error_fg` | `Color` | `rgb(1.0, 0.3, 0.3)` | Foreground color for error messages. |

---

## Custom Commands

Godot-specific ex-commands, in addition to standard Vim commands.

| Command | Alias | Description |
|---------|-------|-------------|
| `:run` | `:play` | Run main scene (F5) |
| `:runcurrent` | `:playcurrent` | Run current scene (F6) |
| `:stop` | | Stop running scene |
| `:zen` | | Distraction-free mode |
| `:unzen` | | Exit distraction-free mode |
| `:GodotBreakpoint` | | Toggle breakpoint |
| `:GodotContinue` | `:cont` | Debugger continue |
| `:GodotNext` | `:next` | Step over |
| `:GodotStepIn` | `:stepin` | Step into |
| `:GodotStepOut` | `:stepout` | Godot's debugger exposes no step-out, so this continues instead and says so in the status bar |
| `:GodotPause` | `:pause` | Pause execution |
| `:FileSystem` | | Focus FileSystem dock |
| `:Inspector` | | Focus Inspector dock |
| `:Scene` | | Focus Scene tree dock |
| `:Script` | | Switch to Script editor |
| `:Output` | | Focus Output panel |
| `:save` | | Save current file, as `:w` |
| `:saveall` | | Save all scenes; keys are ignored while Godot's progress dialog shows, and a failure gives `E514: Failed to save scene` |
| `:savescene` | | Save current scene; a failure gives `E514: Failed to save scene` |
| `:mappings` | | Open key mapping dialog |
| `:panelmap` | | List all panel bindings and rejected config lines, and whether the panel preset is on |
| `:panelmap preset` | | List the bindings `panelmap preset` adds |
| `:panelmap {keys}` | | Explain how `{keys}` resolves in the script editor |
| `:perf` | | Show keystroke performance stats, with the whole-text reads per key Godot typed and the engine's whole-text copies per key it ran from a mapping, macro or repeat |
| `:perf reset` | | Clear the stats and the counters |
| `:perf gate` | | Check the counters since `:perf reset`: at most one whole-text read per key Godot typed, and no whole-text copy for keys the engine ran from a mapping |
| `:vimdebug trace [clear]` | | Print the last 512 keys to Output: each key's route, the mapping prefix it starts and who holds it, the version Godot was given it at, what the pull after it found, and the caret before and after; `clear` empties the list |
| `:vimdebug clock [+N]` | | Show the time new changes get in `:undolist`; `+N` moves it N seconds on for this editor run, to try `:earlier 10s` without waiting |
| `:vimdebug godotundo [off\|shadow\|on]` | | What Godot's undo and redo do to Vim's undo history, for this editor run: `on` moves it, `off` records them as new changes, as 2.0 did, and `shadow` does that and counts them. With no argument, show the mode, where it comes from and the counts ([details](#when-undo-goes-wrong)) |
| `gd` | | Go to the definition of the symbol under the cursor |
| `K` | | Show Godot's documentation tooltip for the symbol under the cursor |

`gd` and `K` are Normal-mode keys rather than ex-commands. They are listed here
because they are Godot integrations rather than Vim engine features.

---

## Preset Mappings

20 built-in presets, togglable via `:mappings` dialog or `.godot-vimrc` preset markers. The dialog's Presets tab starts with the **Panel keys** checkbox for [`panelmap preset`](#the-panel-preset). The dialog edits the active config; opening it on a missing file writes nothing, and your first change creates the file with a header and that change.

| Keys | Action | Default |
|------|--------|---------|
| `jj` | Exit insert mode | off |
| `jk` | Exit insert mode | off |
| `<Space>w` | Save file | off |
| `<Space>W` | Save all | off |
| `<Space>n` | Next buffer | off |
| `<Space>p` | Previous buffer | off |
| `<Space>db` | Toggle breakpoint | off |
| `<Space>dc` | Continue | off |
| `<Space>dn` | Step over | off |
| `<Space>di` | Step in | off |
| `<Space>do` | Continue (Godot exposes no step-out) | off |
| `<Space>r` | Run main scene | off |
| `<Space>R` | Run current scene | off |
| `<Space>S` | Stop scene | off |
| `<Space>e` | FileSystem dock | off |
| `<Space>i` | Inspector dock | off |
| `<Space>s` | Script editor | off |
| `<Space>z` | Zen mode | off |
| `<Space>Z` | Exit zen mode | off |
| `<Esc>` | Clear search highlights | off |

---

## .godot-vimrc Syntax

Place a `.godot-vimrc` file at your project root (`res://.godot-vimrc`) or user directory (`user://.godot-vimrc`). Auto-detected on startup, re-read with `:source`.

### Supported Commands

| Syntax | Description |
|--------|-------------|
| `let mapleader = "x"` | Set leader key (must come before `<Leader>` mappings) |
| `set timeoutlen=N` | Mapping timeout in milliseconds |
| `set {option}` / `setlocal {option}` | Any option from [Vim Options](#vim-options-set); `setlocal` acts like `set` here |
| `filetype plugin on` / `filetype plugin off` | Turn the [filetype plugins](#filetype-plugins) on or off; `filetype on` / `filetype off` turn detection on or off. A leading `:`, a trailing `" comment` and `\| next-command` are accepted. |
| `nmap` / `nnoremap` | Normal mode mapping |
| `imap` / `inoremap` | Insert mode mapping |
| `vmap` / `vnoremap` | Visual mode mapping |
| `omap` / `onoremap` | Operator-pending mode mapping |
| `cmap` / `cnoremap` | Command-line mode mapping |
| `map` / `noremap` | Normal + Visual + Operator-pending |
| `sethandler` | Give a key to Vim or to Godot, per mode ([details](#sethandler)). Refused in a project vimrc under the Sandbox |
| `panelmap` | Bind a key outside the script editor: docks, panels, FileSystem, debugger, completion popup ([details](#panel-key-bindings-panelmap)) |
| `panelunmap` | Remove a panel binding |
| `panelmap preset` | Turn on the shipped panel keys ([details](#the-panel-preset)) |

Every other command the engine runs works too, such as `iabbrev`, `unmap` or
`echo`, and `if has('godot')` … `endif` fences lines meant only for Vim, since
`has('godot')` is true here. A line that fails reports its file, line and error
in Output and `:messages`; a `|` ends a mapping, so write `<Bar>` inside one.

The recursive forms (`map`, `nmap`, `vmap`, `imap`, `omap`, `cmap`) are refused
in a committed `res://.godot-vimrc` under the default `Sandbox` policy whatever
they map to, and so are mappings to GodotVim's own commands such as `:run`. Use
the `noremap` forms there, or put such lines in your own vimrc. See
[Security](#security).

### Key Notation

| Notation | Key |
|----------|-----|
| `<Esc>` | Escape |
| `<CR>` | Enter |
| `<Space>` | Space |
| `<Leader>` | Leader key value |
| `<C-x>` | Ctrl + x |
| `<S-x>` | Shift + x |
| `<A-x>` / `<M-x>` | Alt / Meta + x |
| `<Action>(shortcut path)` | Execute a Godot editor action by editor shortcut path |

### Godot Actions

Invoke any Godot editor shortcut by name using `<Action>` in mappings or `:action` from the command line:

```vim
" In .godot-vimrc: map Leader+s to save
nnoremap <Leader>s <Action>(editor/save_scene)

" From command line
:action editor/save_scene
:actionlist script_text_editor    " list actions matching a filter
```

Use `:actionlist` to browse all available shortcut paths, or see [Godot's default key mapping](https://docs.godotengine.org/en/stable/tutorials/editor/default_key_mapping.html) for the full reference with descriptions.

**Limitation:** Actions in `scene_tree/`, `spatial_editor/`, `canvas_item_editor/`, and `filesystem_dock/` categories will not fire while the text editor is focused. Godot's own code blocks these shortcuts when a text field has focus. Actions in `script_text_editor/`, `script_editor/`, and `editor/` categories work reliably from within the code editor.

### Preset Markers

Control built-in preset state in your config file:

```vim
" preset:enabled        <- active preset
nnoremap <Space>r :run<CR>

" preset:disabled       <- inactive preset
" inoremap jj <Esc>
```

---

## Panel Key Bindings (panelmap)

Everything GodotVim does **outside** the script editor is a table of bindings you can read, change and remove: moving focus between panels (`Ctrl-h/j/k/l`), navigating docks with `h/j/k/l`, the FileSystem file operations (`a`/`d`/`r`/`y`/`R`), the debugger keys (`J`/`K`/`G`/`y`), and Vim's keys on the autocomplete popup (`Ctrl-N`/`Ctrl-P`/`Ctrl-Y`/`Ctrl-E`; Enter, Tab and the arrows are Godot's own popup keys, see [The completion popup](#the-completion-popup), and `Esc` is deliberately not bound there).

Those 26 bindings are not hardcoded. They are `panelmap` lines the plugin writes for itself and hands to the same parser that reads your `.godot-vimrc`. Anything the defaults can express, you can express.

```
panelmap   [<flag> ...] <surface> <lhs> <target> [key=value ...]
panelunmap <surface> <lhs>
panelmap   preset
```

With no config only the 4 completion popup keys are on. The other 22, everything outside the script editor's text, come from the [panel preset](#the-panel-preset).

### The panel preset

The line `panelmap preset` turns on the 22 shipped bindings on `panel`, `dock`, `dock.filesystem`, `dock.debugger` and `searchbox`: Ctrl-h/j/k/l between panels, the dock keys, the FileSystem and debugger keys, and Enter and Esc in a filter box. Without it those keys do what Godot does there, and in the script editor's Normal mode Ctrl-K toggles a comment. The **Panel keys** checkbox at the top of the Mapping Dialog's Presets tab adds or removes the line, and the label under it names the file it writes and who it affects: `user://.godot-vimrc (this project only)`, `res://.godot-vimrc (shared with your team)`, or the Config File Path's file (every project). A preset line the dialog cannot remove, such as one after a `|`, shows the box ticked and greyed.

- Only the exact two words `panelmap preset` turn it on. The line may follow a `|` (`set so=5 | panelmap preset`), and may sit anywhere in the file: the preset loads first and your own `panelmap` and `panelunmap` lines apply on top, wherever they are.
- `panelmap preset {word}`, with one more word, does not turn it on and gives no message at load. It names a preset this version does not have, and `:panelmap` lists it at the end: `ignored: unknown preset name '{word}'`. Two or more words after `preset` are an ordinary panel line, handled as below.
- The line counts only in the active config, the one file GodotVim reads at startup and on a bare `:source`. In a file sourced from it, or with `:source {file}`, it does nothing.
- The preset is per project, as the active config is: `res://.godot-vimrc` belongs to the project, and `user://.godot-vimrc` lives in the project's user data folder. For every project, put the line in the file named by Config File Path.
- With the preset on, Ctrl-h/j/k/l move between panels from Normal mode only. In Visual and Operator-pending they go to Vim, so `vj<C-j>` extends the selection and `d<C-j>` deletes two lines.
- `:panelmap` labels the preset's rows `[preset]` and ends with `panel preset: on`, or `off` with the file to add the line to. `:panelmap preset` lists the 22 rows whether or not they are on. `:mkvimrc` writes the line commented out.

GodotVim 1.10 ignores `panelmap preset` without a message, so a shared vimrc that has it is safe for a teammate who has not upgraded.

### Where the lines go

`panelmap` and `panelunmap` are ordinary `.godot-vimrc` lines. They live in the same file as your `nnoremap` mappings, in any order.

Exactly **one** config file is read, and the first hit wins:

1. **Editor Settings → Plugins → Godot Vim → Mapping → Config File Path**, if you set it
2. `res://.godot-vimrc`, your project root, committed with the project
3. `user://.godot-vimrc`, yours alone, in the project's user data folder

There is no layering between files: if `res://.godot-vimrc` exists, `user://.godot-vimrc` is never read, unless **Security → Project Vimrc** is `Disabled`, which skips the project file. `user://` is not shared between projects: Godot names that folder after the project (**Project Settings → Application → Config → Name**), so two projects share it only when they have the same name. After editing the file by hand, run `:source`. Mappings and the panel binding table are rebuilt from the file, the binding table atomically, so a broken line can never leave a half-built keyset live. Abbreviations, `sethandler` keys and the leader are reset first too. Options are applied on top of the current values, as Vim's `:source` does: an option line you delete keeps its value until a restart.

### Seeing what you have

| Command | What it prints |
|---------|----------------|
| `:panelmap` | Every live binding, grouped by surface, in the exact syntax you would paste back into a vimrc and labelled with where it comes from (`[preset]`, `[user]`, or the shipped provider), every line of your config that was **rejected** and the reason, and whether the panel preset is on |
| `:panelmap preset` | The bindings `panelmap preset` adds, and whether it is on |
| `:panelmap {keys}` | One key, resolved against the script editor in Normal mode, where you typed it: the focus chain that was sampled, the surface stack, which rule won and on which surface, which gate stopped it if none did, and whether the key is consumed |

All three print to the **Output** panel, not the status bar, since a resolution trace is a dozen lines.

Two things to know about `:panelmap {keys}`. The command line belongs to the script editor: it is drawn in the editor's status bar and opens only while the editor has focus, so you cannot type `:` in a dock, and Vim is back in Normal mode by the time the command runs. `:panelmap {keys}` therefore answers for the script editor in Normal mode, and the focus chain it prints is the editor's. Because the completion popup can never be open at that moment, the report also prints a clearly labelled **counterfactual** section showing how the key would resolve if the script editor were in Insert mode with the popup open, and names the Godot shortcuts that decide a key no rule there claims. To check a key in a dock, a panel, the Inspector or a viewport, run bare `:panelmap` and look the key up under that place's surface (see [Surfaces](#surfaces-and-why-deeper-wins)). With the script editor floating in its own window, the report samples the main window's focus instead, which is not the editor. And it answers for the key **as written**: a real keystroke on a non-QWERTY layout also carries a US-QWERTY position that a written left-hand side cannot reconstruct, so a `<physical>` rule may be reachable in practice without appearing in the trace.

A malformed line costs you that line and nothing else. The rest of your config still loads. Where you see a panel line's error depends on where the line is:

- **In the active config, at a tier that admits it** (your own vimrc, a `Trusted` project vimrc, or a project vimrc line the Sandbox passes): `:panelmap` lists it with the reason. It is not in Output, `:messages` or the status bar at load. `:panelmap` needs no setup at all.
- **In a project vimrc under the default `Sandbox`**: a `panelmap` line that does not parse, targets `<Shortcut>(...)` or binds an `editor.*` surface is refused at load with `E48: Not allowed in sandbox` in Output and `:messages`, and counted in the status bar. `:panelmap` does not list it.
- **In any other file** (one sourced from the active config, or with `:source {file}`): panel lines are ignored, and the status bar says `N panelmap line(s) ignored: panel keys come from the active config only`. `:panelmap` does not list them.

To watch the first kind scroll past as the file loads instead, set **Editor Settings → Plugins → GodotVim → Log Level** to `Warn` or `Debug`. **The default is `Off`**, which is exactly why a rejected binding can otherwise look like a key that simply stopped working: the diagnostic exists, it is just not being printed. `Debug` also reports how many bindings were rebuilt. Every other error in the file, and every command the `Sandbox` policy refused, is printed to Output whatever the Log Level: the first 100 of a load, then a line saying how many more there were.

### Rebinding is `panelunmap` + `panelmap`

There is exactly one binding per (surface, key), and a second `panelmap` on the same surface and key replaces the first. But **adding a key never removes the old one**: there is no implicit "move this verb". To relocate a binding, unmap the old key and map the new one:

```vim
" Dock navigation on Colemak's home row instead of j/k.
panelunmap dock j
panelunmap dock k
panelmap <physical> dock n godotvim.item.next
panelmap <physical> dock e godotvim.item.prev
```

Without the two `panelunmap` lines, `j` and `k` would keep working alongside `n` and `e`.

Two more things you can do with `panelunmap`:

```vim
" Turn a key off entirely, d in the FileSystem dock no longer deletes.
panelunmap dock.filesystem d

" Hand a key back to Godot at one surface instead of turning it off.
" `native` stops the lookup here; the key is not passed further up the forest.
panelmap dock.filesystem <C-h> native
```

`panelunmap` and `native` are not the same thing. `panelunmap` removes the rule and lets the search continue to the parent surface; `native` is a rule that terminates the search and gives the keystroke to Godot.

### Surfaces, and why deeper wins

A **surface** is a named place in the editor UI. Surfaces form a tree, and a keystroke is resolved by walking from the surface that has focus **up to the root**, taking the first rule that matches. That is the whole specificity mechanism, there are no priorities to assign.

| Surface | Parent | What has focus there |
|---------|--------|----------------------|
| `panel` | (root) | The root of everything below. Reached by the upward walk and never claimed directly, this is where cross-panel keys belong. |
| `dock` | `panel` | Any focusable `Tree`, `ItemList` or `RichTextLabel`: Scene tree, Output log, built-in docs. |
| `dock.filesystem` | `dock` | The FileSystem dock's tree or file list. |
| `dock.debugger` | `dock` | The Debugger panel's Stack Frames / Breakpoints trees. |
| `searchbox` | `panel` | A dock's filter `LineEdit`: it sits beside a list, tree or log and Godot gives its Enter no job of its own. Usually the box `/` jumps to. |
| `prompt` | `panel` | GodotVim's own FileSystem create/rename prompt. |
| `editor` |, (root) | The attached script editor, in every mode. **Takes no bindings.** |
| `editor.nav` | `panel` | Never has focus. Its rules and `panel`'s become the script editor's Normal-mode mappings (see below). |
| `editor.completion` |, (root) | An **overlay**: the script editor in an insert-like mode, joined per keystroke rather than by focus. Grants the `POPUP` capability while the completion popup is visible. |
| `foreign` |, (root) | Somebody else's text input, a Project Settings field, an addon's editor, or a field beside a list whose Enter Godot handles: the Find and Replace bar, the docs page's Find bar, the FileSystem path field. **Takes no bindings.** |
| `unknown` | `panel` | A focused control none of the above claimed, such as the Inspector's sliders and buttons, or no focus owner at all. The Inspector itself is not a list, so it is not a `dock`. |

Because `dock.filesystem` is deeper than `dock`, `r` renames a file in the FileSystem dock and moves to the previous item everywhere else, same key, two rules, no conflict:

```vim
panelmap dock r godotvim.item.prev
panelmap <physical> dock.filesystem r godotvim.fs.rename
```

Four surfaces stop the walk, in two different ways:

- `editor` and `foreign` are **barriers**. Nothing is looked up there and no ancestor is consulted, which is why `Ctrl-H` still backspaces in a Project Settings field and in Insert mode, and why `d<C-j>` in the script editor deletes two lines. Any `panelmap` on them is rejected.
- `searchbox` and `prompt` are **sealed**: bare keys stop there and reach the control's own input handling, so you can type in a filter box, while keys carrying Ctrl, Alt or Meta keep walking up to `panel`, which is how `Ctrl-h/j/k/l` still escapes them.

The script editor gets panel keys from Vim instead. Each time the config loads, every single key with a rule on `editor.nav` or `panel` is walked from `editor.nav`, and a key whose walk runs an action is run as `nnoremap <silent> {key} <Action>({action})`: with `panelmap preset`, `<C-h>` runs `godotvim.focus.left` in Normal mode. `:panelmap` prints these keys at the end. The mapping is made for the key you type, while Vim processes it, and only in Normal mode where a Normal-mode mapping applies: not after an operator or in the middle of a command, so `d<C-j>` and `<C-w><C-h>` stay Vim's. A count typed before the key is used up by it, as by any mapping, and the action runs once. A key that a mapping of your own, a macro or `:normal` sends is Vim's own key: `nmap Q d<C-h>` deletes a character, and a macro that recorded `<C-h>` moves left when replayed. A Normal-mode mapping of your own that starts with the key wins, whenever you define it. `:nmap` does not list these mappings, because none exists between keys. `panelunmap panel <C-h>` takes the key back everywhere, and `panelmap editor.nav <C-h> native` takes it back in the script editor only. A key whose action needs panel focus (such as `godotvim.dock.search`) or takes parameters gets no mapping and is named in the log.

Only the key **as typed** takes part in that walk. The US-QWERTY positional fallback (see `<physical>` below) is offered to every surface only after the typed key has been offered to all of them, so a positional guess on a deep surface can never beat what you actually pressed on a shallow one.

### Targets

| Target | Meaning |
|--------|---------|
| `godotvim.*` | A registered action id, see the table below. A typo is rejected at load, never a silently dead key. |
| `native` | Give this keystroke back to Godot at this surface and stop walking. |

The target vocabulary is deliberately closed. There is no shell form, no `:` command form, and no way for a binding to expand into another mapping, which is what makes it safe to honour `panelmap` lines from a committed project config (see [Security](#security)).

### Flags

Flags come first, in any order, each at most once.

| Flag | Effect | On `editor.completion` |
|------|--------|------------------------|
| `<physical>` | Also match this rule against the key's **US-QWERTY physical position**, when that differs from what was typed. Opt-in per rule. | Inert: the surface refuses the positional probe (see below) |
| `<void>` | Consume the keystroke whether or not the action succeeded, and stop the walk. Without it, a declining action lets the key fall through. | Live |
| `<norepeat>` | Ignore auto-repeat while the key is held. The rule fires once per press. | Live |
| `<shift>` | Also match this key with Shift held. Only meaningful for named keys (`<CR>`, `<Esc>`, `<Up>`…), `R` is already the shifted spelling of `r`. | Live |
| `<nowait>` | Fire immediately even if this key is also the first key of a longer sequence, instead of waiting `timeoutlen` for the rest. | Inert: multi-key sequences are refused there, so no wait can exist |

**Why the preset's rows carry the flags they do**: these are not decoration, and dropping one has a specific consequence:

- The four `panel` chords are `<physical> <void> <norepeat>`.
  - **Drop `<physical>` and `Ctrl-h/j/k/l` silently stop working on non-QWERTY layouts.** On Dvorak, Colemak or AZERTY, the key in the QWERTY `j` position does not report `j`; the positional probe is the only thing that finds it, and it is offered only to rules that asked for it.
  - **Drop `<void>` and the chords leak to Godot at the edges of your layout.** `godotvim.focus.left` declines when there is no panel to the left; an elastic rule then hands `Ctrl-h` to Godot, which will do something else with it. `<void>` is what makes "no panel that way" a no-op instead of a surprise.
  - **Drop `<norepeat>` and holding `Ctrl-j` queues a focus-grab storm**: roughly twenty deferred focus changes a second for as long as the key is down.
- `dock` and `dock.filesystem` navigation and file-operation keys are `<physical>` for the same layout reason. `<CR>` and `<Esc>` on `dock` are not: named keys have no layout ambiguity.
- The two `searchbox` rules are `<shift>`, so Shift+Enter and Shift+Esc leave the filter box exactly like the unshifted keys, matching what the filter box did before it was a binding table.

If you rebind one of these, carry the flags across. The `:panelmap` listing prints every rule with its flags, so you can copy the line you are replacing.

Two flags are inert on `editor.completion`, for **two different reasons**, and `:panelmap {keys}` prints both: `<physical>` because the surface declares `refuses_positional: true` (inside the attached editor a positional guess would turn a Dvorak `Ctrl-p` into a completion key), and `<nowait>` because the surface is editor-reachable and therefore refuses multi-key left-hand sides at load, so there is never a wait to skip.

### Parameters

Trailing `key=value` pairs, at most **4** per rule. Values are **decimal integers only**: there is no string or enum form.

Parameters are honoured on every surface, `editor.completion` included.

| Parameter | Range | Meaning |
|-----------|-------|---------|
| `count` | `1`–`100` | Repeat the action this many times per keystroke. |
| `replace` | `0` or `1` (default `0`) | On `godotvim.completion.confirm`: with `1`, also overwrite the rest of the word after the caret, like Godot's Completion Replace. |

A `require_selection=` parameter from a v1.8 config still loads and does nothing.

```vim
" Half-page-ish movement in any dock.
panelmap dock <C-d> godotvim.item.next count=10
panelmap dock <C-u> godotvim.item.prev count=10
```

An out-of-range `count` is rejected at load rather than quietly clamped, because an unbounded repeat is a frozen editor rather than a slow keystroke.

### Actions

29 verbs.

**Needs** is what the focused control must be able to *do*, not what class it is. "A vertical cursor" is held by `Tree`, `ItemList` and `RichTextLabel`; "a hierarchy" only by `Tree`; "the FileSystem dock" is granted by the surface rather than the widget, which is what stops `panelmap dock a godotvim.fs.create` from creating files from a focused Scene tree. If the control cannot meet an action's needs, that rule is skipped and the keystroke keeps walking up, it does not die there.

The **`:action`** column marks the verbs that also work by name, from `:action {id}` or `<Action>({id})` in a mapping. The rest need a real keystroke on a real surface, because they act on whatever the keystroke was aimed at.

The **Binding** column is the shipped row: the `editor.completion` rows are on with no config, every other one comes with [`panelmap preset`](#the-panel-preset).

| Action id | Binding | Does | Needs | `:action` |
|-----------|-----------------|------|-------|-----------|
| `godotvim.item.next` | `j` on `dock` | Move to the next item | a vertical cursor | |
| `godotvim.item.prev` | `k` on `dock` | Move to the previous item | a vertical cursor | |
| `godotvim.item.collapse` | `h` on `dock` | Collapse the current item | a hierarchy (`Tree`) | |
| `godotvim.item.expand` | `l` on `dock` | Expand the current item | a hierarchy (`Tree`) | |
| `godotvim.item.activate` | `<CR>` on `dock` | Open or activate the current item | activation (`Tree`, `ItemList`) | |
| `godotvim.dock.search` | `/` on `dock` | Focus the dock's filter box |, | |
| `godotvim.focus.editor` | `<Esc>` on `dock` | Return focus to the script editor |, | yes |
| `godotvim.focus.left` | `<C-h>` on `panel` | Move focus to the panel on the left |, | yes |
| `godotvim.focus.right` | `<C-l>` on `panel` | Move focus to the panel on the right |, | yes |
| `godotvim.focus.up` | `<C-k>` on `panel` | Move focus to the panel above |, | yes |
| `godotvim.focus.down` | `<C-j>` on `panel` | Move focus to the panel below |, | yes |
| `godotvim.focus.cycle_next` | *(unbound, see below)* | Cycle focus to the next panel |, | yes |
| `godotvim.focus.cycle_prev` | *(unbound, see below)* | Cycle focus to the previous panel |, | yes |
| `godotvim.search.accept` | `<CR>`, `<Esc>` on `searchbox` | Leave the filter box, keeping the filter | a text field | |
| `godotvim.fs.create` | `a` on `dock.filesystem` | Create a file or folder | the FileSystem dock | yes |
| `godotvim.fs.delete` | `d` on `dock.filesystem` | Delete the selected path | the FileSystem dock | yes |
| `godotvim.fs.rename` | `r` on `dock.filesystem` | Rename the selected path | the FileSystem dock | yes |
| `godotvim.fs.yank_path` | `y` on `dock.filesystem` | Copy the selected path to the clipboard | the FileSystem dock | yes |
| `godotvim.fs.refresh` | `R` on `dock.filesystem` | Rescan the filesystem | the FileSystem dock | yes |
| `godotvim.debugger.frame_next` | `J` on `dock.debugger` | Select the next stack frame or breakpoint | a vertical cursor | |
| `godotvim.debugger.frame_prev` | `K` on `dock.debugger` | Select the previous stack frame or breakpoint | a vertical cursor | |
| `godotvim.debugger.frame_last` | `G` on `dock.debugger` | Select the deepest stack frame | a vertical cursor | |
| `godotvim.debugger.yank_frame` | `y` on `dock.debugger` | Copy the selected row to the clipboard | a vertical cursor | |
| `godotvim.completion.trigger` | *(unbound: Ctrl+Space is Godot's Completion Query)* | Open the completion popup |, | |
| `godotvim.completion.next` | `<C-n>` on `editor.completion` | Next candidate, opening the popup if closed |, | |
| `godotvim.completion.prev` | `<C-p>` on `editor.completion` | Previous candidate, opening the popup if closed |, | |
| `godotvim.completion.confirm` | `<C-y>` on `editor.completion` | Accept the highlighted candidate (`replace=1` also overwrites the rest of the word) | a visible popup | |
| `godotvim.completion.dismiss` | `<C-e>` on `editor.completion` | Close the popup, keeping insert mode | a visible popup | |
| `godotvim.completion.navigate` | *(unbound: the arrows are Godot's)* | Hand this key to CodeEdit's own popup handling | a visible popup | |

> To bind Ctrl+Space yourself, write `<C-@>`. Godot reports Ctrl+Space as Ctrl+`@` (the terminal NUL convention), so `<C-@>` is the spelling that actually fires. `<C-Space>` parses to a different key and would never match.

**Cycle focus ships unbound.** `godotvim.focus.cycle_next` / `cycle_prev` have no default key: inside the script editor `Ctrl-W w` and `Ctrl-W W` already cycle panels through the Vim engine, and `Ctrl-W` cannot be taken as a panel binding without destroying the `Ctrl-W` sequences in the editor. To reach cycling from a dock, bind it yourself:

```vim
" Cycle panel focus with Alt+] and Alt+[ from anywhere.
panelmap <physical> <void> <norepeat> panel <M-]> godotvim.focus.cycle_next
panelmap <physical> <void> <norepeat> panel <M-[> godotvim.focus.cycle_prev
```

### Multi-key sequences

A left-hand side may be up to 8 keys long, but **only on surfaces the script editor cannot reach**:

```vim
" Legal: dock.filesystem is never live while you are editing a script.
panelunmap dock.filesystem d
panelmap <physical> dock.filesystem dd godotvim.fs.delete
```

`panel` and every `editor.*` surface reject a multi-key binding, and so does any surface that is an ancestor of an `editor.*` surface, `panel` is `editor.nav`'s parent, so `panelmap panel gd …` would be a mapping in the script editor and is refused. Reserving a bare key there would break the Vim sequence that starts with it.

Binding a sequence implicitly reserves its first key on that surface: after the example above, a bare `d` in the FileSystem dock waits `timeoutlen` for the second key. `:panelmap` prints every reservation under the surface that owns it, so this is never invisible. Add `<nowait>` to a shorter rule to opt it out of the wait.

### What gets rejected

Every rejection is reported by `:panelmap` with the offending token named. The common ones:

| Line | Rejected because |
|------|------------------|
| `panelmap sidebar j godotvim.item.next` | no surface named `sidebar` is declared |
| `panelmap Dock j godotvim.item.next` | surface ids are lowercase, `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$` |
| `panelmap dock j godotvim.item.nxt` | no action named `godotvim.item.nxt` is registered |
| `panelmap dock j filesystem_dock/rename` | not an action id and not `native` |
| `panelmap editor <C-h> godotvim.focus.left` | `editor` is a barrier and takes no bindings |
| `panelmap panel gd godotvim.focus.left` | `panel` is reachable from the script editor, so its bindings must be a single key |
| `panelmap panel g godotvim.focus.cycle_next` | `g` begins a Vim command sequence; binding it here would destroy the key that follows |
| `panelmap dock <S-1> godotvim.item.next` | `<S-1>` is `!` on US and `+` on German, write the literal character instead |
| `panelmap dock j godotvim.item.next count=0` | `count` is outside `1..=100` |
| `panelmap <physicl> dock j godotvim.item.next` | unknown flag, expected one of `<nowait> <physical> <void> <norepeat> <shift>` |
| `panelunmap dock j godotvim.item.next` | `panelunmap` takes exactly two operands |

A typo in the **verb** is the one failure `:panelmap` cannot report: `panelmp dock j …` is not a panel line at all, so it is never claimed, never rejected, and never listed. If a rule is missing from `:panelmap` and no rejection mentions it, check the spelling of `panelmap` / `panelunmap` first.

---

## Security

GodotVim defaults to a locked-down security posture:

- **Shell execution disabled**: `:!` commands are blocked by default. Enable in EditorSettings under `security/shell_execution`.
- **File access scoped to project**: `:w`, `:r`, `:e` restricted to `res://` and `user://` paths by default.
- **Project overrides ignored**: Godot lets a project override Editor Settings (`[editor_overrides]` in `project.godot`, which **Override for Project** in the Editor Settings dialog writes). For Shell Execution, File Access Scope, Project Vimrc and Config File Path, GodotVim reads only your own Editor Settings value, so a committed project cannot turn on `:!`, widen file access, trust its own vimrc or point Config File Path at a file of its choosing. Output shows one warning when a project overrides one of them.
- **Sandboxed project vimrc:** Under the default `Sandbox` policy each command of a project-level `.godot-vimrc` is judged as the engine will run it, by **allowlist**: a kind of command the policy does not name is refused. The engine reads the file as Vim does, splitting a line at `|`, joining a `\` continuation line to the line before, and skipping the branches of `:if` not taken, and asks the policy about every command it is about to run. Allowed are `set`, `setlocal` and `setglobal` (not the `shell*` and `*prg` options, `langmap` or `langremap`, nor any option the engine marks secure), `let mapleader`, `filetype` lines, the non-recursive `noremap` forms, `unmap` and `mapclear`, `echo` and `noh`, `panelunmap`, `panelmap preset`, and `panelmap` lines targeting a registered `godotvim.*` action. A condition calls only `has()` and `exists()`, which run nothing. Everything else is refused: abbreviations, `sethandler`, `source`, `let` of a variable, editor commands such as `:w`, GodotVim's own commands, commands the engine lacks, and **every recursive `map` form regardless of its right-hand side** (`map`, `nmap`, `vmap`, `imap`, `omap`, `cmap`), because a recursive expansion can compose safe fragments into a dangerous one at runtime.
  A mapping is judged by what its keys can run. The engine follows the keys through each mode and reports every command line they type, `<Cmd>…<CR>` included, and every key it cannot follow. A mapping is refused when it is an `<expr>` mapping, when its keys run a register (`@a`, `:@a`), the `!` filter, `:normal` or the command-line window, insert a register into a command line, recall history or complete there, or are too complex to follow; when it uses `<Plug>`, or `<Action>(...)` with anything but a registered `godotvim.*` action; and when a command it types would be refused or runs the shell (`:!`, `:r !`, `:w !`), sources a file, defines a mapping, an abbreviation, a handler or the leader, sets a variable, a secure or a blocked option, writes a named file (`:w other.gd`), runs `:mkvimrc`, runs an editor shortcut through `:action`, or runs one of GodotVim's own commands (`:run`, `:save`, ...). A `:g`, `:v`, `:windo`, `:bufdo` or `:tabdo` is judged by the command it runs. A mapping may still type `:w`, `:e {file}`, buffer and window commands and `:s`, as a mapping you type yourself would.
  A command line is judged again when it runs, because a mapping can leave a line open for you to finish and a command-line mapping types into a line you started. Each command of a line that holds a key from a project vimrc mapping, whatever you typed into it, and the same line run again from history or with `@:`, is held to the rule for the commands a mapping types. A refused one does not run, nor does the rest of its line, and the status bar and `:messages` show `E48: Not allowed in sandbox: so f (Sandbox mapping: sources a file)`. Lines you type yourself, and lines of mappings from a trusted vimrc, run as before.
  A refused command does not run, and nor does the rest of its line. It is listed in Output and `:messages` with its line and the reason, `res://.godot-vimrc:7: E48: Not allowed in sandbox: nnoremap <leader>d :normal dd<CR> (runs keys)`, and the status bar counts it; the file is never changed. Three policies: Disabled, Sandbox (default), Trusted. `Disabled` skips `res://.godot-vimrc` and reads your `user://.godot-vimrc` instead.
- **`:source {file}` trusts a file by where it lives**, as startup does: a file under `res://` or inside the project folder follows the Project Vimrc policy, and the status bar says how many commands the Sandbox refused or that `Disabled` refused the file. Any other file is yours and is trusted. A `source` line in a vimrc is answered the same way, and also follows File Access Scope; under the Sandbox it is refused.
- **A trusted vimrc changes settings, not the editor.** `user://.godot-vimrc`, the file named by Config File Path, and a project vimrc under `Trusted` run everything the engine runs, but a line that would act on the editor, such as `:w`, `:e`, `:q`, `:!`, a buffer or window command or one of GodotVim's own commands, gives `E523: Not allowed here` instead of running. Mappings to those commands work.
- **Panel bindings are honoured from a project vimrc**, but only because their right-hand side is a closed vocabulary. Under the default `Sandbox` policy a committed `res://.godot-vimrc` may use `panelunmap` (it can only *remove* a binding), `native` (it can only *reduce* what the plugin consumes), `panelmap preset`, and any registered `godotvim.*` action id with integer-only parameters. None of those can expand into `:!`, `:source`, or another mapping, and an unregistered action id is rejected at load and listed by `:panelmap`. A `panelmap` line that fails to parse is refused rather than trusted, "unparseable" and "harmless" are different claims, and so is one with `<Shortcut>(...)` or on an `editor.*` surface. A refused line is listed in Output with its reason, as above. `Trusted` honours the file verbatim; `Disabled` skips it entirely and reads `user://.godot-vimrc` instead. Lines in `user://.godot-vimrc`, or in a file you named yourself under Config File Path, are trusted at every tier. See [Panel Key Bindings](#panel-key-bindings-panelmap).

---

## Status Bar

A floating overlay anchored to the bottom-right of the editor:

- Mode indicator with per-mode background colors, and the number of cursors when
  there are several: `NORMAL (2 cursors)`
- Command-line prompt with cursor
- Error and info messages
- Pending command display (showcmd: `d2` while waiting for motion)
- Recording indicator with pulse animation
- Pending mapping key display

Those colors are all settings; the table lives with the rest of them under
[Status Bar Colors](#status-bar-colors).

---

## Line Numbers

The **Line Number Mode** setting picks how the number column counts, and
`:set nu` and `:set rnu` change it per editor (below). Only the
numbers change: the breakpoint, fold and signal-connection gutters are
Godot's in every mode.

- **Hybrid** (default): the current line shows its line number, the others their distance from it
- **Relative**: every line shows its distance from the cursor line, which shows `0`
- **Absolute**: Godot's own line numbers, untouched
- **None**: no line numbers

In Relative and Hybrid a closed fold counts as one line, as it does for `j`
and `k`, so the number beside a line is the count that reaches it. After an
operator the count includes hidden lines, so `d2j` over a closed fold can end
before the line numbered 2. The rest follows Godot: **Text Editor > Appearance > Gutters > Show Line Numbers**
decides whether the column is there, and its width, zero padding, minimum
digit count and per-line colours are Godot's. Clicking a number selects
that line, as in Godot, and enters Visual Line mode on it, an empty line and
the last line included; a drag over the numbers is Visual Line in either
direction.

`:set nu` and `:set rnu` pick the mode for one editor: `nu nornu` is
Absolute, `nonu rnu` Relative, `nu rnu` Hybrid and `nonu nornu` None. Each
editor keeps its own pair; other options stay shared. An editor you have
not visited yet starts from the **Line Number Mode** setting (`nonu nornu` while
Godot's Show Line Numbers is off), then the vimrc. A typed `:set nu` stays
in its editor and shows the column even with Show Line Numbers off, and
`:source` or saving key mappings changes an editor's pair only when the
file sets it. Changing **Line Number Mode** or Show Line Numbers resets every
editor to the setting. `:set nu?` reports the global value, which after a
tab switch can differ from what the editor shows.

---

## Custom Cursor

The cursor overlay renders above Godot's native caret using a GLSL difference-blend shader:

- **Block** cursor in Normal, Visual, Select and Command-line mode
- **Beam** cursor in Insert mode (configurable width)
- **Underline** cursor in Replace mode (configurable height)
- **Half block** while `d`, `c`, `y` or a case operator is pending; block for
  every other pending operator, with the hue rotated per operator
- Smooth exponential-decay lerp animation between positions
- Square-wave blink when stationary
- Per-mode colors configurable in EditorSettings
