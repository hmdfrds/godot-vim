# Upgrading

Notes for people arriving from an older release. Nothing here applies to a
fresh install.

## From v2.0.x

**Ctrl+Z and Vim's `u` share one history.** Godot's undo and redo now move
Vim's undo history: Ctrl+Z, Ctrl+Shift+Z, and Undo and Redo in Godot's Edit
menu. After `x`, `x` and Ctrl+Z, `u` undoes the first `x`, or `Ctrl-R` makes
the second again. In 2.0.0 that `u` brought back what Ctrl+Z had just taken, and
`Ctrl-R` had nothing to redo. An undo from the menu also drops an operator that
is waiting, and Ctrl+Z in Visual ends Visual. If your fingers learned to work
around the old way, `u` after Ctrl+Z now goes further back.

**Ctrl+Z can take back a part of one Vim change**, because Godot has more steps
than Vim: one for each key typed in Replace mode, and one for the text Esc puts
on the other lines of a block change. The change is then in two parts. After
`Rabc<Esc>` and Ctrl+Z, `u` goes before the whole change, the first `Ctrl-R`
gives `ab` and the second `abc`.

**A tab reads saved again when Ctrl+Z goes back to the saved change**, and
still does when `u` and `Ctrl-R` leave it and come back.

**A command runs at the cursors Godot shows.** With several cursors, 2.0.0 did
not see that you had moved them with the mouse as long as their number stayed
the same, and the next command ran on the old lines. Now every click counts at
once. `yyp`, `ddp`, Visual commands, mappings, macros and `:normal` work at each
cursor, and the status bar follows their number. Ctrl+Z leaves one cursor, `u`
keeps them. See [Several Cursors](REFERENCE.md#several-cursors).

**`:undo N`, `g-`, `g+`, `:earlier` and `:later` go over all undo branches**, as
in Vim. After `x`, `u`, then `w` and `x`, 2.0.0 had no way back to the first
`x`: `g-` went to the original text, and `:undo 1` stayed on the second `x`. Now
both go to the first `x`. `u` and `Ctrl-R` then stay on the branch you are on.

**Their messages name the change you are at**: `2 changes; before #1`, where
2.0.0 said `2 changes; before`, and `2 changes; after #1` for `:undo 1`, where it
said `undo #1`. `g-` at the original text says `0 changes; before #1`, not
`Already at oldest change`.

**`` `] `` after an undo or a redo of several lines goes to the start of the
last line changed**, as in Vim. 2.0.0 could stop inside it or on the line after.

**`:m` is one undo step and keeps the caret's column.** In 2.0.0 the first `u`
left the line in both places, and the caret went to column 0.

**`:undojoin` joins changes.** `:undojoin | normal x`, or an `:undojoin` in a
mapping or a macro, adds to the change before it, so one `u` takes back both. It
did nothing in 2.0.0. A key you type afterwards starts a change of its own, as in
Vim.

**Insert `<C-o><Esc>` goes back to Insert**, as in Vim. 2.0.0 ended in Normal
mode.

**`:<C-u>` from Visual takes the range off**, in mappings too. In 2.0.0 the
range was put back, so `:<C-u>d` deleted the whole selection. A mapping such as
`vnoremap Q :<C-u>normal! gvd<CR>` now does what it does in Vim.

**A command that takes no range refuses one**, as in Vim. `vnoremap <leader>h
:noh<CR>` now shows `E481: No range allowed`, because `:` from Visual types
`'<,'>`. Write `:<C-u>noh<CR>`, or `<Cmd>noh<CR>` to stay in Visual. The same goes
for `:set` and the mapping commands, and for a count typed before `:`.
godot-vim's own commands, such as `:save` and `:run`, still take one and ignore
it.

**A count before `:` opens the line with a range**: `3:` gives `:.,.+2`, so
`3:d` deletes three lines. 2.0.0 ignored the count.

**`:earlier 10s`, `5m` and `1h` work, and so does `:later` with a time.** In
2.0.0 they moved nothing. `:undolist` shows the time of day of each change.
`:earlier 1f` in a script not saved yet goes to the original text, where 2.0.0
answered `Already at oldest change`.

Smaller fixes:

- `gv` works after an undo. After Ctrl+/ in Visual and its undo, it selects the
  area as it was. The undo of a change made before the first Visual area of a
  script no longer wipes that area.
- `g-` and `g+` in Visual keep Visual on.
- `~` on an empty line is no undo step, so `u` after it undoes the change before.
- An `:nmap` mapping works every time. Every 101st press did nothing, and `200@q`
  with such a mapping in the register stopped early.
- Keys behind a command that changes mappings are kept: with
  `:nnoremap Q :nmap q j<CR>x`, `Q` also runs the `x`.
- After "Recovered from internal error", the key that caused it is not typed into
  the script.

### Settings you stored, and going back

**`:vimdebug engineinsert` is gone**, and so is its hidden setting
`plugins/GodotVim/debug/engine_insert`. If you turned that setting on in your
`editor_settings-4.X.tres`, it is no longer read, Godot types Insert mode again,
and a notice says so at the first key you type in a script.

**To get 2.0's Ctrl+Z back**, run `:vimdebug godotundo off`. It lasts until you
close the editor, and `:vimdebug godotundo on` ends it. To keep it, close Godot
and add this line to the `[resource]` section of its `editor_settings-4.X.tres`:

```
plugins/GodotVim/debug/godot_undo = "off"
```

If you need it, please report what went wrong, with the output of
`:vimdebug godotundo` from before you turned it off.

**A stored `godot_undo` of `"off"` or `"shadow"` keeps 2.0's Ctrl+Z**, and a
notice says so. For the new one, set it to `"on"` or remove the line.

Each of the two notices shows once per Godot version, since 4.6 and 4.7 each
have their own Editor Settings.

## From v1.11.1

2.0 changes who types in Insert mode and which side gets a key both Vim and
Godot use. No setting is renamed or removed.

### What 1.11.1 got wrong with your text

- **`dd` on the last line of a script keeps the final line break.** 1.11.1
  deleted it with the line. The same goes for a count from a line above, `dj`,
  `dk`, `dG`, Visual lines and `:d`. The caret goes to the line above, as in
  Vim, so `ddp` puts the line back and `ddP` swaps the last two lines.
- **`$de` on the header of a closed fold leaves the body alone.** With the
  caret on the header's last character, `de` and `c3w` also deleted the hidden
  lines.
- **`u` takes back `ys`, `ds`, `cs` and Visual `S`.** 1.11.1 left the brackets
  as they were and undid the step before instead. In `a (foo) b`, `x` on the
  `f`, then `cs)]` and `u` gave `a [foo] b`, and a second `u` did not help. Now
  `u` gives `a (oo) b`, and a second one the first text.
- **A mark stays on its line when the line gets shorter.** After `$ma`, with the
  line then shortened or emptied, `` `a `` went into the next line, and an `x`
  deleted there. Now it goes to the last character of the mark's own line. When
  the line grows again, the mark is back at its column.
- **`dw` on the only word of an indented line keeps the indent** also when the
  next line is empty. 1.11.1 took the indent too.
- **`daw`, `caw`, `diw` and `ciw` keep the line break.** `daw` and `caw` on the
  last word of a line, and `diw` and `ciw` on spaces at the end of a line or on
  a line of only spaces, joined the next line to it in 1.11.1.
- **`>w` on the last word of a line indents that line only.** 1.11.1 also
  indented the next line if that one was indented.
- **`u` after an append puts the caret on the line's last character.** 1.11.1
  left it after the line, so a `vd` then joined the next line. The same
  goes for `:undo` and `:earlier`.
- **`g-` and `g+` take back and bring back an Insert.** 1.11.1 answered
  "1 change; before" and left the text as it was.
- **Ctrl-T then Ctrl-U in Insert takes back only what you typed.** On `foo`,
  `A bar<C-t><C-u>` left `fo`.
- **A Godot key pressed in Insert with several carets keeps its edit.** It
  could be lost, with "Recovered from internal error" and a jump to Normal
  mode.

### What your fingers will notice

- **A second operator key cancels the first**, as in Vim. `y>w`, `d=w`,
  `dgUw` and `gUdw` change no text: the `w` only moves the caret. 1.11.1 ran
  one of the two operators or both, so `gUdw` deleted the word.
- **`2dd` on the last line of a script does nothing**, as in Vim. The same goes
  for `2yy` and `3cc`. 1.11.1 took that one line. From a line above it, a count
  that is too large still takes the lines there are.
- **`J` and `gJ` on a closed fold do nothing.** 1.11.1 joined the first hidden
  line to the header. Open the fold with `zo` first.
- **A failed search keeps Visual mode**, as in Vim. `V/nothing<CR>` ended it in
  1.11.1.
- **Insert `<C-o>` at the end of a line acts on the last character**, as in Vim.
  On `abc`, `A<C-o>x` gives `ab`; 1.11.1 deleted nothing. `A<C-o>~` changes the
  case of the last letter, and on `abc def`, `A<C-o>db` gives `abc f`, where
  1.11.1 gave `abc `.
- **`ciw` on an empty line enters Insert**, as in Vim. 1.11.1 stayed in Normal
  mode, so the text you typed next ran as commands.
- **`:undo 0` leaves the caret at the change undone last**, as in Vim. 1.11.1
  went to the top of the script.
- **`w` stops on every empty line**, as in Vim. 1.11.1 skipped every second
  one.
- **`.` and macros repeat Godot's own editing keys.** Ctrl+Backspace,
  Ctrl+Enter, Delete Line, Move Down, Duplicate, and a key typed over a
  Shift+Home or Shift+End selection did nothing in a repeat. Now they act on the
  line the repeat is on. After a selection, `.` selects forward from the caret,
  as Vim's `.` does after a Visual command. Join Lines and Cut (Shift+Delete)
  cannot be repeated: the macro or `.` stops there and says so.

Smaller changes at the end of a script:

- `u` puts the caret back on the last line after a `dd` there, and on the
  empty line below it after a `dd` or `yyp` there. 1.11.1 left it one line
  higher.
- `dap` on the last function leaves the caret on the line above, not on the
  empty line at the end. `cap` there also takes the blank line above the
  function, as in Vim.

### Insert mode

**Insert mode types through Godot.** Auto-indent, brackets, completion,
Backspace and Tab work as without the plugin. A few keys are typed by Vim's
engine with Godot's rules: Replace mode, Vim multi-cursor, Visual-block
insert, an abbreviation trigger and a comment line past `textwidth`.

What you may notice, as keys typed live:

- **Shift+Delete with nothing selected cuts the whole line**, as Godot's Cut
  does. 1.11.1 deleted one character. With Empty Selection Clipboard off in
  Editor Settings, it does nothing.
- Enter between a pair puts the closer on its own line below the indented
  one (`foo(`, `y`, `)`). 1.11.1 left it on the caret's line. This also
  fixes `{` then Enter in a script or shader (#20).
- Enter and `o` after a colon indent one level more also when a comment
  follows it (`if x: # c`).
- Home stops at the indent first, and a second Home goes to the first
  column. 1.11.1 went straight to the first column, as Vim's `<Home>` does.
- Shift+Left and Shift+Right select a character and the next key types over
  the selection. 1.11.1 moved a word, as Vim's `<S-Left>` does. Shift+Up,
  Shift+Down, Ctrl+Shift+Left and Ctrl+Shift+Right select too, where they
  only moved the caret.
- Ctrl+Right stops at the end of the word. 1.11.1 went to the start of the
  next one.
- Left at the start of a line goes to the end of the line above, and Right
  at the end goes to the line below.
- On a wrapped line, Up and Down move by screen row.
- `"""` in GDScript closes to `""""""`, and `/*` in a shader closes to
  `/**/`. Where Vim's engine types (the list above) neither is closed: it
  pairs single characters only.
- Ctrl+Shift+P opens the Command Palette, Ctrl+Shift+Down adds a caret,
  and Ctrl+Shift+V and Shift+Insert paste. Vim's Ctrl keys now need exactly
  Ctrl, so Ctrl+Shift+W no longer deletes a word.
- A mapping's text no longer opens the completion popup.
- Ctrl+Z while you type takes back the typed run, and after Esc the whole
  Insert, not one piece of it.
- Shift+Enter is Vim's Enter on Godot 4.5 and 4.6, where Godot binds it to
  nothing, and Godot's own new line on 4.7 and later. A macro, `.`, a count
  and a mapping of `<CR>` take it as Enter on every version.

Fixed on the Vim side of Insert:

- A second Ctrl-U deletes back past the start of the Insert, and the first
  one stops at the indent. Ctrl-U now obeys `'backspace'`: without `start`
  in it, text from before the Insert stays. Backspace itself is Godot's and
  ignores the option.
- Esc expands an abbreviation typed just before it. Ctrl+C ends an Insert
  without its count: `3ifoo<C-c>` types one `foo`.
- Page Down typed before the completion popup opens moves the caret down a
  page, as in Godot. In 1.11.1 it did not.
- `<C-o>` followed by an Ex command (`<C-o>:set tw?<CR>`) returns to Insert.
- `<C-o>u` takes back what you typed before it in the same Insert, and typing
  goes on from there. 1.11.1 undid nothing.
- `.`, a count and a macro repeat text typed after Ctrl+X. 1.11.1 left it out.
- Ctrl+G in Insert uses up the next key, as in Vim. In 1.11.1 a mistyped one
  took a second Esc to leave Insert.
- Ctrl+\ Ctrl+N leaves Insert as Esc does, without repeating a count. It did
  nothing in 1.11.1.
- `u` takes back an Insert with a `<C-o>` command in steps: the text typed
  after the command, the command, the text before it. On `abc`,
  `ifoo<C-o>xbar<Esc>` gives `foobarbc`, `u` then gives `foobc`, and a second
  one `fooabc`. In 1.11.1 the first `u` changed nothing there, and at the end of
  a line it took back everything at once.
- Esc right after Enter removes an indent you did not use, as it did after
  `o`. After either, `j` and `k` go to the column the indent had, as in Vim;
  type `0` first for the first column.

**`.`, counts, macros and mappings type through Godot too.** The keys are
typed again where the caret is, so the repeat follows the line it lands on:

- `3A(x<Esc>` nests, `a(x(x(x)))`, as typing it three times does.
- `.` repeats Delete, Ctrl-W and Ctrl-T as keys. After an arrow it repeats only
  what you typed since, as in Vim.
- `.` after an accepted completion repeats the accepted word, also for a
  click on a popup row. If the accept replaced text after the caret, `.`
  replaces as many characters there, up to the end of the line.
- Ctrl+Z after a `.`, a macro or a mapping undoes all of it in one step.
- A macro keeps the arrows, Home, End and page keys you press in Insert, as
  before. Its Left, Right and Home move as Godot's do. Up and Down move by
  text line, `<PageUp>` and `<PageDown>` by Vim's page, and `<C-Left>` and
  `<C-Right>` by Vim's words, which can stop at another column than Godot's.

**`:normal` ends as Vim's does.** `:norm A;` is back in Normal mode, where
1.11.1 stayed in Insert. Without a range it runs once, from the caret. It is
one undo step, also over a range and under `:g`.

[A list of what a replay types and who types it](https://github.com/hmdfrds/godot-vim/blob/main/scripts/godot-suite/REPLAYS.md)
is kept beside the tests.

**An Insert mapping's first key shows at once.** With `inoremap jk <Esc>`,
Godot types the `j` as you press it. `k` takes it back and runs the mapping;
any other key keeps the `j`. This works with the completion popup open.

**An `<expr>` Insert mapping runs when `'timeoutlen'` ends the wait.** With
`inoremap <expr> j "Q"` and `inoremap jk Z`, `j` and a pause typed nothing in
1.11.1. Now it types `Q`.

**Completion ends with Insert.** A popup Godot opens just after Esc is
closed, and Insert Ctrl-A no longer opens one for the text it puts back.

**An input method is off outside Insert, Replace and the command line.**
Godot turned it back on in Normal mode each time it drew the caret. This has
not been tried with a real input method yet: please report how yours does.

### Keys

**Each key goes to one side: Vim, Godot or nothing.** To move a key, use
these, in the order GodotVim asks them:

1. **Your own mapping** wins, except on a key an open completion popup uses.
   In a docked editor it now also wins on Godot's line operations: Alt+Up,
   Alt+Down, Delete Line, Duplicate Selection, Duplicate Lines, and Join
   Lines on Godot 4.7 and later.
2. **`:sethandler`**, per key and mode. It now wins over Passthrough Keys,
   and a key given to Vim never reaches Godot: with `sethandler <C-s> a:vim`,
   Ctrl+S no longer saves in Insert or Normal, nor with `v:vim` in Visual.
   1.11.1 saved in all three.
3. **Passthrough Keys**, in Editor Settings, gives a key to Godot in every
   mode. This is the simplest way to hand one over, and the only one that
   works when the project's own vimrc is read under the Sandbox.
4. **A shortcut you assigned** in Editor Settings > Shortcuts goes to Godot.
   In 1.11.1 Vim took it when it knew the key.
5. **Vim Keys Priority**, a new setting, on by default: a key Vim uses stays
   with Vim when Godot binds it by default too. Off, it goes to Godot, except
   on the command line.

Esc, Ctrl+C and Ctrl+[ stay with Vim through 4 and 5.

**Only the keys you add count as assigned.** Add Ctrl+X to Select All, and
Ctrl+X selects all while Ctrl+A still increments. A key you add to a built-in
action that types, deletes or moves the caret, such as Backspace, goes to Godot
in Insert and Replace only. A key you add to one for lists, dialogs or the
completion popup, such as `ui_down`, stays with Vim in the script. A change to
a shortcut applies from the next key.

**Unused keys no longer type into the script.** `Q`, `\` and other keys Vim
does nothing with are swallowed in Normal, Visual and Operator-pending (#36).
So are Shift+Enter, Shift+Backspace, Shift+Delete, Shift+Tab, Ctrl+Enter,
Ctrl+Backspace and Ctrl+Delete in Normal and Visual, which edited the text, and
Tab in Visual.

**A key Vim waits for goes to Vim.** After `<C-r>`, an operator or `f`, the
next key never acts on the completion popup, and the popup closes. `<C-r>`
then Enter no longer accepts a completion.

**Mappings follow Vim's state.** A Normal mapping of `~` no longer applies to
the second key of `g~`, an `onoremap` applies after an operator
(`d<C-j>`), and an `xnoremap` applies in Visual, where 1.11.1 ignored it.

**Select mode.** Typing over the selection types the key once (`gh` then `x`
on `def` gives `xef`, not `xxef`). Ctrl+S saves and stays in Select, Ctrl+Z
undoes, and Tab does nothing; 1.11.1 changed to Visual instead.

**Keys typed behind a save wait for it.** Keys typed while `:w`, a close or a
tab switch is under way run after it, in Vim, so a Ctrl+Z typed then does not
reach Godot. `<C-w>` commands from Visual end Visual first.

**`:sethandler` needs a `<...>` key.** A line without a key, such as
`sethandler i:vim`, was skipped without a word and is now an error: `E521:
sethandler needs a key first, as in <C-a> i:vim`. A bare letter, as in
`sethandler J n:host`, was an error before and still is: use a mapping, or
Passthrough Keys. `x:` means Visual only, `s:` Select only and `v:` both.

**Panel keys in the script editor go through Vim.** If your config turns
on `panelmap preset` or has `panelmap` lines for `panel` or `editor.nav`,
those keys no longer act before Vim sees them in the script editor. Typed
in Normal mode, each still runs its action, now as a Vim mapping made for
that key, `nnoremap <silent> <C-h> <Action>(godotvim.focus.left)` and so
on. Two things differ from 1.11: a count typed before the key is used up
(`2<C-l>x` deletes one character, not two), and a macro records the key
and, replayed, does what Vim does with it. A Normal-mode mapping of your
own that starts with the key still wins, and `:panelmap` lists the keys.
Visual, Operator-pending, Insert and the other modes are unchanged.
`panelunmap panel <C-h>` gives the key back to Vim and Godot. Each project
tells you this once, in Output and as a toast, when the config gives the
script editor at least one key.

### What GodotVim tells you, once

- **After the upgrade**, the first key you type in a script lists the Vim
  keys your own shortcuts now give to Godot, in Output and a toast. Once per
  Godot minor version, since each has its own Editor Settings. Nothing shows
  if there are none.
- **The first time you press a key both sides use**, such as Ctrl+O (Vim's
  jump back, Godot's Open Scene), Output names the side that got it and how
  to hand it to the other. Once per key and side in each project.
- **A Passthrough Keys entry Godot would get anyway** in that mode is named,
  once per entry and mode in each project. It may still matter in the other
  modes.

These notices start with Passthrough Keys because only one vimrc is read. A
project's `res://.godot-vimrc` wins over your `user://.godot-vimrc`, and
under the default Sandbox its `sethandler` lines are refused. Where that is
so, the notice says it. To use `:sethandler` there, set Project Vimrc to
`Trusted`, or to `Disabled` to read your `user://.godot-vimrc`, or name your
own file in Config File Path.

### Options

**More options follow Godot.** `softtabstop`, `smarttab`, `autoindent`,
`smartindent` and `cindent` have no effect: Godot types those keys. The `[`
and `]` flags of `whichwrap` are always on, as Godot's Left and Right always
wrap. `:set sts=4` answers `Owned by the editor, not set: 'softtabstop'`. A
vimrc line is named in Output once and the rest of it applies. `expandtab`,
`shiftwidth` and `tabstop` follow Godot as before.

**`:set startofline` is an error**, `E519: Option not supported: startofline`,
where it was ignored without a word. GodotVim always keeps the caret's column,
as Neovim does by default. In a vimrc the error is listed in Output and the
lines after it are still read.

### Folds and the view

**A jump into a closed fold opens it.** A search, a mark, `G`, `{n}%` or `b`
that lands inside a closed fold opens it with the caret on the target. 1.11.1
left the fold closed and put the caret on the line after it. This also happens
in a mapping, `nnoremap Q /foo<CR>x`, also one that waits for `'timeoutlen'`.
Vim leaves the fold closed after a mapping, but Godot cannot show a caret
inside a closed fold.

**`o` on a closed fold opens a line below the fold**, not inside it.

**`dj` onto a closed fold, and `dk` from its header, take the whole fold and
nothing more**, as in Vim. 1.11.1 left an extra empty line behind.

**Ctrl-D and Ctrl-U count a closed fold as one row**, and `H`, `M`, `L` and
the scroll keys count wrapped rows.

**`'scrolloff'` holds in more places.** `zt`, `zb` and Visual mode keep that
many rows from the edge. A mouse drag does not, as in Vim.

### Going back

**To get 1.x typing back, in 2.0 only**, run `:vimdebug engineinsert on`. 2.1.0
removed the command and its setting. Vim's engine then types Insert mode from
the next time you enter it, until you close the editor; `off` gives it back to
Godot. Left at the start of a line and Right at its end still go to the next
line over, where 1.11.1 stayed on the line. To keep it on, close Godot and add
this line to the `[resource]` section of its `editor_settings-4.X.tres`:

```
plugins/GodotVim/debug/engine_insert = true
```

The setting is not shown in the Editor Settings dialog, and Godot keeps that
file per minor version, so 4.6 and 4.7 each need the line.

**Going back to 1.11.1 keeps every setting.** 1.11.1 ignores Vim Keys
Priority, `debug/engine_insert` and the new entries in
`godot_vim_notices.cfg`.

### Known differences

What `.` and macros cannot repeat is listed under
[Known limits](REFERENCE.md#known-limits).

- **The empty line at the end of a script.** Godot shows one after the final
  line break. Vim has no such line and stops on the last line of text. Here
  `G`, `j` and other motions still go onto it, as in 1.11.1. So `Gdd` removes
  only the final line break: use `Gkdd` to delete the last line of text. And
  `dj` on the last line of text deletes that line, where Vim does nothing.
- **A floating script editor.** With the script editor in its own window,
  Godot's line operations (Move Up, Move Down, Delete Line, Duplicate
  Selection, Duplicate Lines, and Join Lines on 4.7 and later) run before a
  mapping of the same keys. Docked, the mapping wins.
- `Ax<C-o>dd` keeps the caret's column, so with `bar` on the next line the
  next key goes after it. Vim goes to the first non-blank, because its
  `'startofline'` is on by default. GodotVim does not have that option.
- The header of a closed fold is ordinary text, as Godot draws it: `w` walks
  its words, and `dw`, `cw`, `x`, `dd`, `yy`, `cc`, `>>` and Visual lines there
  act on the header only. A count goes on into the hidden lines: `2dd` takes
  the header and the first of them. Vim takes the whole fold.
- After Ctrl-D, Ctrl-U and the other scroll keys the caret can stay on the
  top line. Vim keeps it `'scrolloff'` rows down.
- A key typed in Insert takes longer than in 1.11.1: about 1.7 times as long
  in a script of 1,000 lines and 1.4 times in one of 10,000, where the slowest
  key measured took 9 ms.

## From v1.11.0

**`u` back to the saved text clears the modified marker.** After `x :w x
u` the tab no longer shows `(*)`, and `:q` closes it without E37. The
same holds for `<C-r>`, `:undo N`, `:earlier` and `:later` when they land
on the saved text, and the text goes into Godot's Script or Shader too, so
closing the tab and reopening shows that text. Only the last
write counts: after `x :w x :w u` the buffer is still modified, and an edit
that happens to restore the saved text (`ia<BS><Esc>`) stays modified, as
in Vim.

**A reload is no longer counted as a write.** When Godot (or a plugin)
replaced a tab's text and dropped its undo history, `:earlier 1f` used to go
back to that reloaded text as if it had been saved. It now counts only
real writes, and answers "Already at oldest change" when there are none.
`u` back to the reloaded text still clears the modified marker.

## From v1.10.0

**Panel keys are off unless your vimrc turns them on.** With no config,
GodotVim no longer binds keys outside the script editor's text: Ctrl+H/J/K/L
between panels; `h`, `j`, `k`, `l`, `/`, Enter and Esc in a dock; `a`, `d`,
`r`, `y` and `R` in the FileSystem dock; `J`, `K`, `G` and `y` in the
Debugger; Enter and Esc in a dock's filter box. Those keys now do what
Godot does with them. The four completion popup keys (`Ctrl-N`, `Ctrl-P`,
`Ctrl-Y`, `Ctrl-E`) stay on. To get the 1.10 keys back exactly, add this
line to your vimrc, or tick **Panel keys** at the top of the Mapping
Dialog's Presets tab, which writes it for you:

```vim
panelmap preset
```

The line acts in the active config only, and that file is per project:
`res://.godot-vimrc` belongs to the project, and `user://.godot-vimrc`
lives in the project's user data folder, which Godot names after the
project. To have the keys in every project, put the line in a file named
by **Mapping > Config File Path**, which replaces a project's
`res://.godot-vimrc`. Your `panelunmap` and `panelmap` lines still apply on
top, and `:panelmap` ends with `panel preset: on` or `off`. GodotVim 1.10
ignores the line without a message, so a shared `res://.godot-vimrc` with
it stays quiet for a teammate who has not upgraded. Each project tells you
this once, in Output and as a toast.

**Ctrl+K and Ctrl+L reach Godot in the script editor.** Without the
preset, Ctrl+K toggles a comment in Normal mode (#42), and Ctrl+L does what
Godot does: Go to Line on 4.5, nothing on 4.6 and later. Ctrl+H and Ctrl+J
are Vim's: they move left and down. With the preset, Ctrl+H/J/K/L move
between panels from Normal mode only. In Visual and Operator-pending they
go to Vim, so `vj<C-j>` extends the selection and `d<C-j>` deletes two
lines; 1.10 moved focus instead. A `panelmap editor.nav <C-k> native` line
now applies in Normal mode only.

**Indent follows Godot, and `:set` cannot change it.** `expandtab`,
`shiftwidth` and `tabstop` take the script editor's values before every key:
Editor Settings > Text Editor > Behavior > Indent, or Edit > Indentation
(Convert Indent to Spaces and the like). A typed `:set sw=2`, `:set et`,
`:set ts=8` or `:setlocal` of one of them is put back at the end of that
key, with one message, `'shiftwidth' follows Godot: Editor Settings > Text
Editor > Behavior > Indent, or Edit > Indentation`. Setting the value Godot
already has is silent. If the same key already edited text with the
refused value, as a mapping `nnoremap Q :set sw=2<CR>>>` does, the message
says so and `u` undoes it. In a vimrc, a `set et`, `sw` or `ts` that
differs from Godot is named in Output (`user://.godot-vimrc:3: 'sw'
ignored: Godot sets indentation (...)`) and counted in the status bar,
once per file content in each project; the rest of its line still applies.
Change the indent in Godot's settings instead, and delete those lines.
After Convert Indent to Spaces, `>>` now shifts with spaces, where 1.10
mixed a tab with spaces.

This retracts part of a note under [From v1.8.0](#from-v180):

> **`:set` values now survive unrelated Editor Settings changes.** Every
> change to any Editor Setting used to push all of GodotVim's settings into
> the engine again, and copy tab size, indent size and spaces-or-tabs from the
> script editor, which undid a `:set tw=0`, `:set ignorecase` or `:set ts=8`
> from your vimrc or the command line. Now a setting is pushed only when it
> changes, and the indent is copied only when the script editor's own indent
> changes.

The indent no longer survives: a `:set ts=8` or `:set et` that outlived
Godot's indent gave a script mixed tabs and spaces, which Godot reports as
an error and fixes only on save (#35). `:set tw=0` and `:set ignorecase`
still survive unrelated Editor Settings changes.

**`:set nu` and `:set rnu` change the gutter, in one editor.** Before, the
column followed the **Line Number Mode** setting alone and the options did
nothing. Each editor keeps its own `number` and `relativenumber`. An editor
you have not visited starts from Line Numbers (None is `nonu nornu`,
Absolute `nu nornu`, Relative `nonu rnu`, Hybrid `nu rnu`; with Godot's
Show Line Numbers off, `nonu nornu`), then your vimrc. So a vimrc
`set nonu` hides the numbers in every editor until you change Line Numbers
or Show Line Numbers, which resets every editor to the setting. A typed
`:set nu` stays in its editor and shows the column even with Show Line
Numbers off. `:set nu?` reports the global value, which after a tab switch
can differ from what the editor shows.

**`:w` is Godot's own Save.** It runs the File menu's Save for the tab, as
Ctrl+S does, so Godot's save settings apply: with Convert Indent on Save,
Trim Trailing Whitespace On Save or Trim Final Newlines On Save (Editor
Settings > Text Editor > Behavior > Files), the first `:w` may reindent or
trim the whole file. The message, `"res://main.gd" 12L, 240B written`,
counts the text as saved. When Godot skips the save, nothing is reported
written: the message starts with `not written:` and gives the reason. When
another program changed an open script's file, Godot may ask in its "Files have
been modified outside Godot" dialog instead of saving; answer it there and `:w` again.
`:w!` saves the same way and cannot get past that dialog. `:w {other file}`
still writes a copy.

**`:w` in a built-in script saves its scene, as Godot's Save does.** Godot
then saves every open script with unsaved changes too, after formatting
every open tab by the settings above. The message names each file Godot
wrote with it: `...written; Godot also saved res://main.tscn, res://b.gd`.
On Godot 4.8 a `:w` in a built-in script with no unsaved changes writes
nothing and says `not written`.

**Shaders and text files save and close from Vim.** `:w`, `:q`, `:wq` and
`:q!` work in the Shader Editor and in text file tabs, where 1.10 stopped
`:w` with `E382` and asked for the Shader Editor's own Save. `:q!` puts a
shader's text back from its file before closing, and closes a text file
without saving it. A built-in script or shader with unsaved changes still refuses `:q!`, because
its text is part of the scene: Scene > Reload Saved Scene discards it.
`E382` remains where no File menu of Godot's saves the editor, such as an
addon's own text editor.

**`:x`, `ZZ` and `:wq` no longer write an unchanged file.** With no unsaved
changes they only close the tab, and `:up` writes nothing. Vim's `:wq`
always writes (`ex_docmd.c`); GodotVim cannot tell `:wq` from `:x` yet, so
both act like `:x`. `:wa` runs Godot's Save All and then names any tab it
left unsaved (`not written: ...`), such as a shader tab Godot's Save All
skipped. `:close`, `<C-w>c` and `<C-w>q` close the tab, where they only
logged a line. `:qa`, `:qa!` and `:wqa` still act on the current tab only.

**Edits typed after `:w` in the same key, mapping or frame are saved with
it.** Writes, closes and tab switches run in the order typed, one per frame,
after the key that asked for them, so `:w | bn` saves the tab you typed it
in and then switches. Text a mapping changes after its `:w` is already in
the buffer when Godot saves, and the message ends with `(includes later
edits from the same command)`. `:q!` waits behind a queued save, so
`:w | q!` writes, then discards and closes. A failed save drops the rest of
its `|` line.

**`u` after `:e!` brings the discarded text back.** `:e!` on the tab's own
file loads it from disk as one undo step. `%` and other spellings of the
path work.

**`:earlier 1f` counts Godot's saves.** Ctrl+S, Save All, autosave, `:w`
and a tab saved while you were in another one each make a save point.
Reloads, `:q!` and `:e!` do not.

**A selection Godot makes in Normal mode stays Godot's.** The Find bar,
Select All and Duplicate Selection used to put GodotVim in Visual mode. Now
the selection stays as Godot shows it, the cursor goes to its start, and a
Vim key acts at the cursor. To change a match, search with `/pattern` and
use `cgn` or `dgn`.

**Godot's undo and redo leave nothing selected.** Godot's own undo or redo
(Ctrl+Z, or Undo and Redo in its Edit menu) outside Insert mode leaves one
caret at the start of the text it restored. From Visual mode it leaves
Visual first, so `gv` still selects what you had.

**Visual from a mouse drag ends where Godot's highlight ends,** on the
character before the pointer; 1.10 took one character more. A drag in
Normal mode enters Visual once, shaped by Godot's selection: a triple click
or a line-number click gives Visual Line in either direction. Find Next with
Visual on selects exactly the match. A click outside the selection leaves
Visual as Esc does: `'<`, `'>` and `gv` keep it, and no jump or macro key is
recorded.

**`u` undoes a Godot edit as its own step.** Replace All, a menu action, a
reload from disk and the formatting Save All does to another tab each come
back with one `u`. A completion accepted just before the next key no longer
breaks Esc then `u` (#34).

**Project Vimrc `Disabled` reads your own `user://.godot-vimrc`.** In 1.10
a project with a `res://.godot-vimrc` under `Disabled` read no vimrc at
all. Now the user file is the active config at startup, for a bare
`:source` and in the Mapping Dialog. Config File Path still comes first. A
bare `:source` with no user file says `E484: Can't open file
user://.godot-vimrc`.

**The Mapping Dialog writes only what you change.** Opening it on a missing
vimrc writes nothing, where 1.10 wrote `let mapleader = " "` and
`set timeoutlen=1000` at once. Your first edit creates the file with a
header and that edit. If 1.10's dialog created your vimrc, its
`set timeoutlen=1000` line overrides **Mapping > Timeoutlen** each time
the vimrc loads: delete it if you did not mean it.

**Keys wait while Godot saves.** During `:saveall` and `:savescene`, keys
are ignored while Godot's progress dialog shows, as without GodotVim.
`:saveall` and `:savescene` report `E514: Failed to save scene` when Godot
fails.

## From v1.9.3

**Your vimrc now runs in full, and you see what fails.** Lines that
GodotVim used to skip without a word now run, or report an error with the
file and line, in Output (`user://.godot-vimrc:12: E492: Not an editor
command: Foo`) and in `:messages`. Output shows them with Log Level at its
default `Off`, the first 100 of a load and then how many more. The status
bar says "Config file sourced" only when nothing failed; otherwise it
counts the errors and the commands the Sandbox refused, and a config
loaded at startup shows its count when the first script opens. A ported
terminal vimrc can report many errors the first time: read them in Output
and fence what is Vim-only, as below.

**Vim commands GodotVim lacks report an error.** `syntax on`,
`colorscheme`, `autocmd`, `highlight` and `call` give `E319: Sorry, the
command is not available in this version`, and a misspelt command gives
`E492`. Editor commands do not run from a vimrc: `:w`, `:e`, `:q`, `:!`,
buffer and window commands, and GodotVim's own commands such as `:run`
give `E523: Not allowed here`. A mapping to them works as before. Options
GodotVim lacks, such as `set nocompatible` or `set mouse=a`, are accepted
without a word where they gave E518.

**Fence the Vim-only parts with `has()`.** `:if`, `:elseif`, `:else` and
`:endif` work in a vimrc, and `has('godot')` is true in GodotVim, so one
file can serve both:

```vim
if !has('godot')
  syntax on
  colorscheme desert
endif
```

**A bare `|` ends a mapping, as in Vim.** `nnoremap <leader>y :echo
"a|b"<CR>` maps `<leader>y` to `:echo "a` and reports `E471: Argument
required` for the rest. Write `<Bar>` or `\|` for a `|` inside a mapping.
The Mapping Dialog now writes `<Bar>` for a `|` you type, and keeps a line
that holds several commands as you wrote it.

**`let mapleader = "\<Space>"` works.** It makes Space the leader. Without
the backslash, `"<Space>"` is a leader of seven keys, `<`, `S`, `p`, `a`,
`c`, `e` and `>`, as in Vim. `let mapleader = " "` works too.

**Reloading starts from a clean slate.** `:source`, saving key mappings
and startup now also clear abbreviations and `:sethandler` keys and reset
the leader to `\` before the file runs, as they already cleared mappings,
so a line you delete takes effect. Options keep their values, as in Vim.
The default multi-cursor bindings (`<C-S-Down>`, `<leader>mn` and the
rest) are now installed when there is no vimrc, and when Project Vimrc is
`Disabled`. In your own vimrc, `iabbrev` and the other abbreviation lines
now load.

**The project vimrc Sandbox judges what runs.** Under the default Sandbox
policy a committed `res://.godot-vimrc` is no longer commented out line by
line. GodotVim reads each command as it will run and allows or refuses
that command; a refused one is listed in Output with its line and reason
(`res://.godot-vimrc:7: E48: Not allowed in sandbox: nnoremap <leader>d
:normal dd<CR> (runs keys)`), and the file is not changed. Refused now,
though v1.9.3 kept them:

- `<expr>` mappings, and mappings whose keys run a register (`@a`, `:@a`);
- the `!` filter (`!ip`), `:normal`, and the command-line window (`q:`);
- writes to a named file (`:w other.gd`) and `:mkvimrc`;
- `:action` and `<Action>(...)` with a Godot editor shortcut such as
  `editor/save_scene`; GodotVim's own `godotvim.*` actions still pass;
- mappings to GodotVim's own commands (`:run`, `:save`,
  `:GodotBreakpoint`, ...), which most of the presets use.

Allowed now, though v1.9.3 stripped them: `:mapclear`, `:echo`, `:noh`,
`:if` blocks, a `\` line continuing the line before it (judged with that
line), and a `|` inside a `:set` comment. To keep a refused line, put it in
your own vimrc, `user://.godot-vimrc` or the file named by Mapping >
Config File Path, which are trusted. Only one file is read and
`res://.godot-vimrc` wins over `user://.godot-vimrc`, so in a project with
a committed vimrc use Config File Path, or set Security > Project Vimrc to
`Trusted` for a project you trust.

**A project vimrc mapping's command line is judged when it runs.** A
command you finish on a line a project vimrc mapping left open, or one a
project command-line mapping completes, is held to the same rule as the
mapping. A refused one shows `E48: Not allowed in sandbox: ... (Sandbox
mapping: ...)` and does not run. Lines of your own vimrc's mappings run
as before.

**`:g` and `:v` run the rest of the line.** Every `|` command after the
pattern runs on each matching line in turn, so `:g/^/m0` reverses the
lines. A command line splits at `|` as in Vim, and an error ends it:
`:set nosuch | set ic` leaves 'ignorecase' off.

**`:set` stops at its first bad argument**, with Vim's message, and
`:set inv{option}` inverts the option. 'langremap' is on by default, as in
Vim.

**`i<Esc>` leaves no undo step**, so a `u` after it undoes the change
before.

**`u` after a macro that only moves undoes the change before it.** After
`x`, a macro that changes nothing, such as one recorded with `qqjq` and
played with `@q`, left the next `u` with nothing to undo. Now `u` restores
the `x`.

**Insert `<C-o>` no longer shows "Internal: orphaned undo group
recovered".** The command after `<C-o>` runs while the Insert session is
still open, and GodotVim took that for a lost undo group and dropped the
session's start. `u` after such a session still left its text. Since 2.0.0 it
takes back the text typed after the command, then the command, then the text
before it.

**Ctrl+Z after a `u` that changed nothing undoes one step.** After `x`,
`x`, a `guu` on a line already in lower case and `u`, Ctrl+Z also undid
the first `x`, often more, and could log an error. Now it undoes the
second `x` only.

**`undolevels` defaults to 10000**, the size of GodotVim's undo store. It
was unlimited. A vimrc that sets it still wins, and a larger value also
makes the store larger.

**`{` and `}` stop only where Vim's do.** They stop at an empty line, a
line that starts with a form feed and an nroff macro line such as `.PP`,
the lines Vim's `findpar()` stops at. A line that holds only spaces or tabs
no longer stops them. Godot keeps the indent on a new line, so in a script
they often jump further than before. To make a line that stops them, leave
it empty; Godot can trim trailing whitespace when it saves (Editor
Settings > Text Editor > Behavior > Files > Trim Trailing Whitespace On
Save).

**`d}`, `y}`, `gq}` and `)` take in the last character at the end of the
text.** When the motion runs into the end of a text with no newline after
it, `d}` deletes, `y}` yanks and `gq}` formats up to and including the last
character, and so does an operator with `)`, as in Vim. They left that
character out. In a text that does end in a newline, `d}` from the start
of the last paragraph takes its lines whole, where Vim leaves an empty line.

## From v1.9.2

**Restart the editor after replacing the addon or rebuilding its library.**
GodotVim no longer reloads while the editor runs. That reload left it inert,
with `i` typed into the script as text, and quitting the editor afterwards
could crash it.

**The starter config is now `.godot-vimrc.example`.** Godot on Windows read
`.godot-vimrc.sample` as an audio resource and logged two errors on the
first start. If you copied the new addon over the old folder rather than
replacing it, delete `addons/godot_vim/.godot-vimrc.sample`.

## From v1.9.1

**Building from source needs Rust 1.94 or newer.** GodotVim is now built
with godot-rust 0.5.5, which needs it, and an older toolchain stops with a
message naming that version. Nothing changes in the editor, and a release
download needs no Rust at all.

## From v1.9.0

**A project vimrc line with several commands is judged command by
command.** Under the default Sandbox policy, a line was judged by its first
command, so `set so=5 | nnoremap x :!cmd<CR>` passed because it starts with
`set`. Now every command after a `|` must pass on its own, or the whole line
is commented out with the usual `" [sandbox] stripped` reason. Write a bar
meant for a mapping's right-hand side as `\|` or `<Bar>`, as Vim needs too;
those stay part of the mapping.

**The project vimrc sandbox strips more.** A mapping whose command line
defines a mapping, an abbreviation, a handler or the leader, or sets a
blocked option such as `shell`, is now commented out, and so are
`langmap` and `langremap` lines. Blanks other than space and tab, such as
a non-breaking space, are read as the engine reads them, and colons before
a command are skipped as in Vim, so a command hidden behind either is
caught. A `:g` or `:v` command is judged by the command it runs, so
`:g/pat/source file` is stripped as `:source file` is. The filter does not
follow modes, so a `/` or `?` typed in Insert mode is read as a search, and
a key it cannot follow there strips the mapping: `inoremap <C-k> // <C-o>A`
is stripped. Every `:` a mapping types is read as starting a command line,
since the filter cannot tell when it is a key's argument, as in `f:`, so
`:e res://source/main.gd<CR>` is stripped: from the `:` of `res:`,
`//source/main.gd` would run `:source`. `<Cmd>e res://source/main.gd<CR>`
opens no command line and is kept. A `cmap` is judged with what you may
have typed before it, so `cnoremap w!! w !sudo tee % > /dev/null` is
stripped: after a `'` you typed, it filters lines through the shell. Put
such lines in your own `user://.godot-vimrc` if you need them.

**`:q!` discards your changes.** It used to mark them saved and close the
tab while Godot kept them in its in-memory copy of the script, so opening
the file again showed the discarded text as if it had been saved. Now `:q!`
loads the file's text from disk into the script, then closes the tab. In a
built-in script it refuses and keeps the tab open, because the text is part
of the scene; Scene > Reload Saved Scene discards it. A shader, a text file
or a script with no file yet is refused too while it has unsaved changes,
because GodotVim cannot put the file's text back there: undo the changes,
then `:q`.

**`:q`, `:wq` and the other close commands work on Godot 4.5.** `:q`, `:wq`,
`:x`, `ZZ`, `:close`, `<C-w>c`, `:tabclose` and `:bd` reported success there
and closed nothing. They now use Close from the editor's File menu, in the
script editor and in the Shader Editor alike, as on 4.6 and later. Where no
File menu of Godot's can close the editor you typed them in, they stop with
a message instead.

## From v1.8.2

**The completion popup follows Godot again.** Six notes:

1. **Enter and Tab accept the highlighted row**, as they do with the plugin
   off. v1.8 accepted only a row you had moved onto. Which keys accept is now
   whatever **Editor Settings > Shortcuts** says for Completion Accept
   (`ui_text_completion_accept`) and Completion Replace
   (`ui_text_completion_replace`), read on every key press. On Godot 4.6.2
   and later plain Enter and Tab accept and their Shift forms replace; on 4.5
   to 4.6.1 it is the other way round, and GodotVim follows either. Keypad
   Enter, Shift+Enter, Shift+Tab, Page Up and Page Down now do what Godot does
   with the popup open, and so does any key you add there.

2. **The popup opens after Code Complete Delay** (Editor Settings > Text
   Editor > Completion), not on the first letter you type, and Esc inside the
   delay opens nothing. With Code Complete Enabled off it still never opens
   while you type; `Ctrl-Space`, `Ctrl-N` and `Ctrl-P` still open it at once.
   Backspace no longer opens it, as in Godot, where only typing starts the
   delay.

3. **Delete the lines v1.8 asked you to add.** `require_selection=` is
   ignored now, and a `<CR>` or `<Tab>` row on `editor.completion` still wins
   over your Shortcuts, so on Godot 4.5 to 4.6.1 it would accept where Godot
   replaces:

   ```vim
   panelmap editor.completion <CR> godotvim.completion.confirm require_selection=0
   panelmap editor.completion <Tab> godotvim.completion.confirm require_selection=0
   ```

4. **To keep Enter a newline and accept with Tab only** (what keeping just
   the `<Tab>` line above gave you), delete that line too and, in Editor
   Settings > Shortcuts, remove Enter and keypad Enter from Completion Accept
   (on Godot 4.5 to 4.6.1, from Completion Replace). It is Godot's own
   setting, so it also holds with the plugin off.
   `panelunmap editor.completion <Tab>` no longer frees Tab while the popup is
   open; the Shortcuts do. Enter and Tab act on an open popup first, and
   Ctrl+Space always does, so an Insert mapping of one of them does not fire
   then; to let it fire, remove the key from Completion Accept, Completion
   Replace or Completion Query.

5. **Ctrl+Space is Godot's Completion Query** in Insert, Replace and Virtual
   Replace. `panelunmap editor.completion <C-@>` no longer brings back Vim's
   `i_CTRL-@`, which pastes your previous insert and leaves Insert: the row it
   removed is gone, and the line does nothing. Remove Ctrl+Space from
   Completion Query in Shortcuts instead, and the key reaches Vim.

6. **A mapping like `inoremap jk <Esc>` no longer corrupts an accept.** A popup
   key typed while the `j` waits for its `k` inserts the `j` first and then
   acts on the popup, as Vim does. v1.8 accepted first and appended the `j`
   after the completed word.

The shipped `editor.completion` rows are now only Vim's: `Ctrl-N`, `Ctrl-P`,
`Ctrl-Y` and `Ctrl-E`, so `:panelmap` lists 26 bindings instead of 31.

**`:w` no longer writes a shader into your script.** GodotVim runs in the
Shader Editor too, but `:w` saved the text of the editor you typed it in into
the script editor's current script. With a `.gdshader` focused, `:w` replaced
the open `.gd` file with the shader's text, and `:wq`, `:x`, `ZZ`, `:wqa` and
`:save` did the same. These commands now save only when typed in the script
editor's current script. Anywhere else they stop with `E382: Cannot write`
and change no file; save a shader with the Shader Editor's own Save. If you
used `:w` in a shader before, check the script that was open at the time: it
may hold the shader's text.

**`:q` in a shader checks the shader.** It used to refuse with `E37` when the
current script had unsaved changes, although only the shader tab would close,
and it could close a shader with unsaved changes without a word. It now
checks the editor you typed it in. `:e! {file}` typed in a shader no longer
loads the current script's text into the shader; it opens the file.

**`:source` works, which it has not done since 1.0.** A bare `:source` gave
`E471: Argument required`, and `:source {file}` showed the file in the status
bar instead of sourcing it. Now `:source` and `:source $MYVIMRC` re-read your
`.godot-vimrc` as the `:mappings` dialog does, and `:source {file}` sources
another file on top of it. Advice to run `:source` after editing the vimrc,
here and in issue replies, now holds. See
[`:source`](REFERENCE.md#configuration-and-misc) for what a project file is
allowed.

**The Sandbox strips more of the mappings that reach `:source` or `:!`.**
Under the default Project Vimrc policy, a mapping in a committed
`res://.godot-vimrc` was stripped only when a space followed `:source` or
the `!` came right after the `:`. `:source<CR>`, `:silent !cmd`,
`:noh<Bar>!cmd`, `:<Space>so file`, a `<Cmd>so file<CR>` sequence and a
command assembled with command-line editing keys (`:o file<Home>s<CR>`) all
passed. They are now stripped too, with the usual `" [sandbox] stripped`
comment. The Sandbox still does not analyse register execution (`@a`,
`:@a`), the `!` filter operator, `<expr>` mappings, or keys run through
`:normal` or `:global`, so a right-hand side that reaches `:source` or `:!`
only through one of those is not caught. Put a mapping you want kept in
`user://.godot-vimrc`.

**The line-number column keeps Godot's own gutters.** GodotVim used to hide
Godot's line-number and fold gutters and draw copies of both. Now it changes
only the numbers: it replaces them in Relative and Hybrid and hides them in
None. The breakpoint, fold and signal-connection gutters are always Godot's.

- **Absolute** is Godot's own line numbers, untouched.
- The fold arrows are Godot's, so turning off **Code Folding** under
  **Text Editor > Appearance > Lines** hides them, as it does without
  GodotVim.
- **Show Line Numbers** under **Text Editor > Appearance > Gutters** turns
  the column on and off at once, whatever the Line Numbers mode. It used to
  take effect only after switching scripts.
- The column has Godot's width, zero padding (**Line Numbers Zero Padded**),
  minimum digit count, and the script editor's colour for type-safe lines.
- In Relative and Hybrid a closed fold counts as one line, as it does for
  `j` and `k`. A number past a closed fold is smaller than before, and
  typing it before `j` or `k` now lands on that line.
- Clicking a line number selects that line, as in Godot, and enters Visual
  Line mode on it. The numbers used to ignore clicks.
- A triple-click enters Visual Line mode on that one line. It used to take
  the line below too, so `d` deleted two lines.

The **Line Number Mode** setting keeps its options and your stored choice.

**Godot's Find bar keeps Enter and Escape.** GodotVim took any text field
beside a list or tree for a dock filter box, so in the script editor's Find
and Replace bar Enter and Escape moved focus away instead of finding the
next match or closing the bar. The docs page's Find bar and the FileSystem
path field lost Enter the same way. Fields whose Enter Godot handles are now
left to Godot like any other Godot text field, so Escape closes the Find bar
and returns to the script, and `Ctrl-h/j/k/l` there do what Godot does
instead of moving focus. Filter boxes such as the Scene and Filter Scripts
boxes work as before.

**A project can no longer change GodotVim's security settings.** Godot lets
a project override Editor Settings (`[editor_overrides]` in `project.godot`,
which **Override for Project** in the Editor Settings dialog writes).
GodotVim used to honour such an override for Shell Execution, File Access
Scope, Project Vimrc and Config File Path, so a committed `project.godot`
could turn on `:!` or have its own vimrc trusted. These four now always come
from your own Editor Settings, and Output shows one warning when a project
overrides one of them. If you set such an override on purpose, for example
Project Vimrc `Trusted` for one project, set it in Editor Settings instead;
the override is ignored.

## From v1.8.0

**Textwidth now defaults to `0`, as in Vim.** With the old default of 80,
typing in Insert mode on a line longer than 80 characters broke the line,
because vim-core's `formatoptions` contains `t`. In GDScript that splits a
statement, and the break could also misplace the characters typed next.

1. **If you never changed Textwidth**, it moves to `0` the first time this
   version loads: when you restart the editor, or when you disable and enable
   the plugin again under Project Settings > Plugins. Nothing breaks lines
   while you type, and `gq` formats at 79 columns.
2. **If you set another width**, such as 100, it is kept. Typing past it
   now wraps only comments in GDScript and shaders, as described below. Set
   it to `0` to stop wrapping entirely.
3. **If you deliberately wanted exactly 80**, set it again under
   **Godot Vim > Editor > Textwidth**. Godot saved the old default of 80
   for everyone, so an 80 stored by an earlier version cannot be told apart
   from a setting nobody touched, and it moves to `0` once. An 80 you set
   from now on is kept.

**`:set` values now survive unrelated Editor Settings changes.** Every
change to any Editor Setting used to push all of GodotVim's settings into
the engine again, and copy tab size, indent size and spaces-or-tabs from the
script editor, which undid a `:set tw=0`, `:set ignorecase` or `:set ts=8`
from your vimrc or the command line. Now a setting is pushed only when it
changes, and the indent is copied only when the script editor's own indent
changes.

**GDScript wraps only comments, never code.** GodotVim now detects each
script's filetype and runs Vim's filetype plugins for it, transcribed from
Vim 9.1 (see [Filetype Plugins](REFERENCE.md#filetype-plugins)). With a
Textwidth above `0`:

- GDScript, shader and C# code no longer breaks while you type. `#`, `##`,
  `//` and `///` comment lines break at the last blank before the width
  and continue with the same indent and leader. For GDScript and shaders
  this deliberately differs from Vim's `gdscript.vim` and `gdshader.vim`,
  which let code wrap.
- JSON and `.cfg` values never wrap. Markdown and text wrap as prose, as in
  Vim.
- The break no longer misplaces or deletes the characters you type, and it
  happens where Vim breaks: when you type a non-blank character past the
  width, at the last blank before the cursor.

Nothing wraps unless you set a width, since the default is now `0`.

**`formatoptions` and `comments` can be set.** `:set fo-=t`,
`:setlocal fo+=t` and `:set comments^=b:##` work as in Vim, including in a
`.godot-vimrc`. `:setlocal` changes typing as well as `gq`, and a
change to an Editor Setting wins over an earlier `:set` everywhere, in every
script.

**`commentstring` is per script.** It used to be copied from the script
editor's comment delimiters into the global value on every tab switch, so a
shader's `//` could reach the next text file. Each script with comment
delimiters (GDScript, shaders, C#) now gets its own value from them once,
so a `set commentstring` in your vimrc reaches only scripts without
delimiters, such as text files. A `:setlocal commentstring` you make
overrides it in that script and stays with it.

**To keep the old behaviour** (Vim's defaults in every script, so code wraps
with a width set), turn off **Godot Vim > Editor > Filetype Plugin**, or put
`filetype plugin off` in your `.godot-vimrc`. The commentstring still comes
from the script editor either way.

## From v1.7.x

The completion popup keys now resolve through the same pipeline as every
other panel binding, and three long-standing defects went with the old
transport. Four notes:

1. **Tab and Enter accepted only a candidate you chose.** v1.9.0 reverted
   this: they accept the highlighted row again, as in Godot, and follow your
   Editor Settings > Shortcuts. See [From v1.8.2](#from-v182), which also
   says which v1.8 lines to delete.

2. **Ctrl-Space, Ctrl-N and Ctrl-P now open the popup.** They never did: the
   old gate read a `CodeEdit` flag Godot's script editor never sets, so
   Ctrl-Space fell through to Vim's `i_CTRL-@`, which pastes your previous
   insert and exits Insert mode. If you relied on that, remove Ctrl+Space
   from Completion Query in Editor Settings > Shortcuts (since v1.9.0; v1.8
   used `panelunmap editor.completion <C-@>`).

3. **`<C-y>` and `<C-e>` are claimed while a popup is visible**: explicit
   accept and close-keeping-text, Vim's own popup keys. With no popup up they
   still reach vim-core's copy-character-above / copy-character-below
   untouched.

4. **Completion bindings now honour `:set langmap`, `<void>`, `<norepeat>`
   and `key=value` parameters**, all of which parsed and did nothing before.
   A project-level `.godot-vimrc` under the `Sandbox` policy can no longer
   bind keys on an `editor.*` surface (a committed vimrc could otherwise
   consume Escape inside Insert mode); your user-level vimrc is unaffected.

One residual: inside a `<C-x>` completion submode, Escape does not fire a
mode change in the engine, so the popup closes on the second of the two
presses you were already making.

The shipped `<Esc>` row on `editor.completion` is gone, with no behaviour
change: one press still closes the popup and leaves Insert, through the
engine. If you want the two-stage Escape (first press closes the popup and
stays in Insert, second press leaves), it is now one line:

```vim
panelmap editor.completion <Esc> godotvim.completion.dismiss
```

## From v0.x

v1.0 was a complete rewrite. Settings, the config format and the internals are
all different.

1. Remove the old `addons/godot_vim/` folder from your project before
   installing the new one.
2. Old GodotVim keys in your editor settings are harmless and ignored, but you
   can delete every line starting with `plugins/GodotVim` for a clean slate.
   The file is:
   - Windows: `%APPDATA%\Godot\editor_settings-4.tres`
   - Linux: `~/.config/godot/editor_settings-4.tres`
   - macOS: `~/Library/Application Support/Godot/editor_settings-4.tres`
3. Recreate your key mappings. v0.x stored them in editor settings; v1.x reads
   them from a `.godot-vimrc` file in your project. `:mkvimrc` writes a
   starter with every preset listed and commented out.

## From v1.6.x

With no `.godot-vimrc`, the keyset is unchanged. The keys outside the text
buffer (panel focus, dock navigation, FileSystem and debugger operations, the
completion popup) became a rebindable table in v1.7.0; the shipped defaults are
what they were. See [Panel key bindings](REFERENCE.md#panel-key-bindings-panelmap).

One difference you may notice: `Ctrl+Enter` no longer confirms a completion.
The old popup handler matched `Enter`, `Tab`, `Escape`, `Up` and `Down` while
ignoring modifiers, so every modified variant was swallowed too. `<CR>` now
means `<CR>`, and modified variants reach the Vim engine. To restore the old
`Shift+Up` behaviour:

```vim
panelmap <shift> editor.completion <Up> godotvim.completion.navigate
```
