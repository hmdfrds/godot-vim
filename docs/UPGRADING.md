# Upgrading

Notes for people arriving from an older release. Nothing here applies to a
fresh install.

## From v1.11.1

**Panel keys in the script editor go through Vim.** If your config turns
on `panelmap preset` or has `panelmap` lines for `panel` or `editor.nav`,
those keys no longer act before Vim sees them in the script editor. Typed
in Normal mode, each still runs its action, now as a Vim mapping made for
that key, `nnoremap <silent> <C-h> <Action>(godotvim.focus.left)` and so
on. Two things differ from 1.11: a count typed before the key is used up
(`2<C-l>x` deletes one character, not two), and a macro records the key
and, replayed, does what Vim does with it. A Normal-mode mapping of your own that starts with
the key still wins, and `:panelmap` lists the keys. Visual,
Operator-pending, Insert and the other modes are unchanged.
`panelunmap panel <C-h>` gives the key back to Vim and Godot. Each project
tells you this once, in Output and as a toast, when the config gives the
script editor at least one key. Going back to 1.11.1 keeps every setting.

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
On Godot 4.8-rc1 a `:w` in a built-in script with no unsaved changes writes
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
session's start. `u` after such a session still leaves its text, until
vim-core keeps what you type after the command in the session.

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
character out.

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
   and later plain Enter and Tab accept and their Shift forms replace; on 4.4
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
   over your Shortcuts, so on Godot 4.4 to 4.6.1 it would accept where Godot
   replaces:

   ```vim
   panelmap editor.completion <CR> godotvim.completion.confirm require_selection=0
   panelmap editor.completion <Tab> godotvim.completion.confirm require_selection=0
   ```

4. **To keep Enter a newline and accept with Tab only** (what keeping just
   the `<Tab>` line above gave you), delete that line too and, in Editor
   Settings > Shortcuts, remove Enter and keypad Enter from Completion Accept
   (on Godot 4.4 to 4.6.1, from Completion Replace). It is Godot's own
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
