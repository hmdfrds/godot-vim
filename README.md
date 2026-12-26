<p align="center">
  <img src="media/icon.png" alt="GodotVim Logo" width="128" height="128" />
</p>

<h1 align="center">GodotVim</h1>

<p align="center">
  <b>Vim emulation for Godot's built-in script editor.</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Godot-4.5%2B-478cbf?logo=godot-engine&logoColor=white" alt="Requires Godot 4.5 or newer">
  <a href="https://store.godotengine.org/asset/hmdfrds/godotvim/">
    <img src="https://img.shields.io/badge/Godot%20Asset%20Store-GodotVim-478cbf?logo=godot-engine&logoColor=white" alt="Godot Asset Store listing">
  </a>
  <a href="https://github.com/hmdfrds/godot-vim/actions/workflows/ci.yml">
    <img src="https://github.com/hmdfrds/godot-vim/actions/workflows/ci.yml/badge.svg" alt="CI">
  </a>
  <img src="https://img.shields.io/github/license/hmdfrds/godot-vim" alt="License">
</p>

<p align="center">
  <img src="media/hero.gif" alt="GodotVim Demo" width="800" />
</p>

---


## Requirements

Godot 4.5 or newer, and Godot's own script editor. The plugin has no effect in
Rider, VS Code or any other external editor. Prebuilt binaries cover Linux and
Windows x86_64, macOS universal, and Godot's Android editor on arm64 and x86_64
([experimental](#the-android-editor-experimental)); Linux arm64, and any Linux
with glibc older than 2.34 (Ubuntu 20.04, Debian 11, RHEL 8), need a
[source build](docs/BUILDING.md). On 4.5, `d` and `r` in the FileSystem dock
do nothing, because they use an API Godot added in 4.6.

## Installation

### From the Godot asset library

1. In your project, open the asset library tab and search for **GodotVim**. The
   listing is at
   [store.godotengine.org/asset/hmdfrds/godotvim](https://store.godotengine.org/asset/hmdfrds/godotvim/).
2. **Download**, then **Install** with **Ignore asset root** left checked.
   Unchecking it puts the files in the wrong place.
3. **Project > Project Settings > Plugins**, enable **GodotVim**.
4. Restart the editor.

### From a release zip

1. Download `godot-vim-vX.Y.Z.zip` from the
   [releases page](https://github.com/hmdfrds/godot-vim/releases/latest).
2. Extract it. The folder inside contains `addons/` and nothing else. `LICENSE`,
   `README.md`, `docs/` and `.godot-vimrc.example` all live inside
   `addons/godot_vim/`, so installing the addon cannot overwrite anything in
   your project root.
3. Copy `addons/godot_vim/` into your project, giving
   `<your-project>/addons/godot_vim/`.
4. **Project > Project Settings > Plugins**, enable **GodotVim**.
5. Restart the editor.

Every release also publishes a `.sha256` beside each binary, a CycloneDX SBOM, a
VirusTotal scan result and a GitHub build provenance attestation.

## Quick start

Open any script. The caret turns into a block and a mode indicator appears at the
bottom right of the editor. That indicator is how you know the plugin is running.

| Keys | What happens |
|------|--------------|
| `i` | Enter Insert mode |
| `Escape` | Return to Normal mode |
| `dd` | Delete the current line |
| `ci"` | Change the text inside quotes |
| `/pattern` | Search forward |
| `:w` | Save the file, with Godot's own Save |
| `:q` | Close the tab |
| `:run` | Run the project (F5) |

Nothing needs configuring; the plugin works with no config file at all. When you
do want one, `:mkvimrc` writes `res://.godot-vimrc` with all 20 built-in presets
listed and commented out, and `:mappings` opens a dialog that edits the same file
for you. Keys outside the script editor, such as `Ctrl+h/j/k/l` between Godot
panels, are off until your vimrc has the line `panelmap preset`, or you tick
**Panel keys** in that dialog.

## The Android editor (experimental)

Godot's Android editor loads the same addon: install it as above, in the
project on the device. Support is experimental, and it is made for a hardware
keyboard, Bluetooth or USB.

- **Chords use Ctrl.** Android keeps Cmd and Meta for itself, so Godot never
  sees them: `<C-w>`, `<C-r>` and the rest are Ctrl. Alt (Option on a Mac
  keyboard) is Alt.
- **Esc may act only when you release it.** Keyboard apps such as SwiftKey
  take the press of Esc and pass on only the release, so a release that had
  no press counts as Esc. **`Ctrl+[`** is Esc too.
- **Back is Esc** in the script editor, the Back key and the back gesture
  alike. **Input > Back As Escape**, a setting only the Android editor lists,
  turns that off.
- **The on-screen keyboard works in Insert mode only, and only as well as it
  can.** It sends every key as a change to the text, which Normal mode would
  run as commands, so it is off outside Insert and Replace mode, and off
  altogether while a hardware keyboard is connected. In Insert mode, tap the
  editor to bring it up; turning off word prediction in the keyboard app
  helps. It has no Esc, and Back closes it first: press Back again, or map
  one, such as `inoremap jk <Esc>`. Leaving Insert with Back after the
  keyboard was up can leave the keyboard app holding the input, so the next
  keys go through it, until you tap the editor. Leaving with `Ctrl+[` avoids
  that.
- **Touch.** A tap moves the cursor and a double tap selects a word, as a
  mouse click does, and a one-finger drag selects text rather than scrolling.
  The touch actions panel's Undo, Redo, Cut, Copy and Paste buttons send
  Ctrl+Z, Ctrl+Y, Ctrl+X, Ctrl+C and Ctrl+V, so they do what those keys do in
  Vim (Ctrl+V starts Visual block mode), not what their labels say. The panel
  hides while a hardware keyboard is connected.

To read GodotVim's log on a computer, see
[docs/DEBUGGING.md](docs/DEBUGGING.md#in-the-android-editor).

## Features

### The full Vim grammar

```
[count] [register] operator [count] motion/textobject
```

`d2w`, `ci"`, `gUiw`, `>ap`. Operators compose with motions and text objects the
way they do in Vim. Counts multiply, registers route the output, and `.` repeats
the last edit, including multi-key operator sequences.

Text objects include `iw`/`aw`, `ip`/`ap`, the quote and bracket pairs, and the
aggregate objects `ib` (tightest enclosing bracket, `<>` included), `iq` (any
quote), `ii` (indent level), `im` (symbol) and `ie` (entire buffer). Visual block
supports `I` and `A`. Surround is built in: `ys{motion}{char}`, `ds{char}`,
`cs{old}{new}`. For multiple cursors, `gb` adds one at the next match of the word
under the cursor, `gB` at the previous, `gs` skips one, and carets you added with
the mouse are imported before each keystroke, so Godot's multi-caret editing and
Vim's stay in sync. The status bar shows the count, for example
`NORMAL (3 cursors)`.

[Motions](docs/REFERENCE.md#motions) ·
[Operators](docs/REFERENCE.md#operators) ·
[Text objects](docs/REFERENCE.md#text-objects) ·
[Registers and macros](docs/REFERENCE.md#registers-and-macros)

### Godot types, Vim commands

In Insert mode your keys go to Godot's own script editor, so auto-indent,
brackets, completion, Backspace, Tab and Shift+arrow selection work as without
the plugin. GodotVim records what Godot typed, so `.`, counts and macros
repeat it, [with a few limits](docs/REFERENCE.md#known-limits). A few keys are
typed by Vim's engine with Godot's rules, such as those in Replace mode and
with several cursors.

Each key goes to one side, Vim or Godot. Outside Insert and Replace, a key
neither of them uses goes to nobody instead of typing into the script. Vim's
keys come first. To change that:

- **Give a key to Godot**: add it to **Input > Passthrough Keys** in the
  plugin's settings, as in `<C-a>,<C-v>`.
- **Assign a shortcut** in Editor Settings > Shortcuts, and it goes to Godot
  without any other step.
- **Give Godot its own shortcuts back**, such as Ctrl+A for Select All: turn off
  **Input > Vim Keys Priority**. Vim's command-line keys stay with Vim.
- **Choose per mode**: `sethandler <C-a> n:host i:vim` in your vimrc.

A mapping of your own wins over all four, except on a key the open completion
popup uses. The first time you press a key both sides use, Output says who got
it and how to change it.

[Insert mode](docs/REFERENCE.md#insert-mode) ·
[Which side gets a key](docs/REFERENCE.md#which-side-gets-a-key)

### Built for Godot

- **`:run`** and **`:runcurrent`** launch scenes, **`:stop`** stops them
- **`:GodotBreakpoint`** toggles a breakpoint, **`:next`** and **`:stepin`** step
- **`:w`, `:q` and `:wq` use Godot's own Save and Close**, so scripts, shaders and text files save exactly as Ctrl+S saves them, Godot's save settings included. `:q!` discards your changes, in shaders too, and `u` after `:e!` brings the discarded text back
- **Indent follows Godot**: `expandtab`, `shiftwidth` and `tabstop` come from the script editor, so `>>` and `o` indent as Godot does
- **`gd`** goes to a definition, **`K`** opens Godot's documentation tooltip for the symbol under the cursor
- **The completion popup works as in Godot**: it opens after Code Complete Delay, and Enter, Tab and the arrows do what your Editor Settings > Shortcuts say. **`Ctrl-N`** and **`Ctrl-P`** cycle it, **`Ctrl-Y`** accepts and **`Ctrl-E`** dismisses it
- **`Ctrl-O`** and **`Ctrl-I`** follow the jump list across tabs, not just inside one file
- **`Ctrl-W h/j/k/l`** and **`Ctrl-W w`** move and cycle focus from the script editor
- **`:zen`** toggles distraction-free mode

With the line `panelmap preset` in your vimrc (or **Panel keys** ticked in
`:mappings`), Vim keys reach the rest of the editor too:

- **`Ctrl+h/j/k/l`** moves focus between the script editor, scene tree, inspector and FileSystem dock, from Normal mode. From inside a dock, **`Escape`** returns focus to the editor.
- **`h/j/k/l`** navigate a focused dock, **`/`** jumps to its search box
- **FileSystem dock**: `a` create file or directory, `d` delete, `r` rename, `y` yank path, `R` refresh
- **Debugger dock**: `J` and `K` walk stack frames and breakpoints, `G` jumps to the deepest frame, `y` yanks the row

Without it those keys do what Godot does, and in the script editor's Normal
mode Ctrl+K toggles a comment. The line counts per project, like the vimrc
that holds it, unless that vimrc is the one named by Config File Path, which
every project reads. Its 22 bindings and the 4 completion popup keys are config lines rather than
hardcoded match arms, so `panelunmap` and `panelmap` in your `.godot-vimrc`
replace any of them. `:panelmap` prints every live binding in the exact
syntax you would paste back into a vimrc, and says whether the preset is on.

[All Godot commands](docs/REFERENCE.md#custom-commands) ·
[Panel key bindings](docs/REFERENCE.md#panel-key-bindings-panelmap)

<p align="center">
  <img src="media/dock_filesystem.gif" alt="Panel navigation" width="800" />
  <br><em>With <code>panelmap preset</code>: Ctrl+h/j/k/l between docks, then Vim keys inside them</em>
</p>

<p align="center">
  <img src="media/docs.gif" alt="Go-to-definition and hover docs" width="800" />
  <br><em>K for the documentation tooltip, gd for go-to-definition</em>
</p>

### Search, replace and history

Search is incremental, and `:s/old/new/g` highlights every match region in yellow
while you are still typing the pattern, so you see what will change before
pressing Enter. Set **Inccommand** to `off` if you would rather not have the
preview. `:g`, `:v`, `:norm`, `:sort`, `:retab` and `:center` are all available.

Undo is a tree, not a line: `:undolist` lists the branches, `:undotree` draws
one, `g-` and `g+` walk it, and `:earlier` and `:later` take a count, a time
(`10s`, `5m`, `1h`) or a save point (`1f`). Godot's Ctrl+Z and its Edit menu move
the same tree, so `u` and Ctrl+Z can be mixed. Folds respond to `zo`, `zc`, `za`,
`zM` and `zR`, and a search or jump into a closed fold opens it. Marks are local and global, and `:marks`, `:jumps`, `:changes`,
`:reg` and `:messages` show the current state.

[Ex commands](docs/REFERENCE.md#standard-ex-commands) ·
[Undo tree](docs/REFERENCE.md#undo-tree) ·
[Folds](docs/REFERENCE.md#fold-commands)

<p align="center">
  <img src="media/incremental_search_replace.gif" alt="Incremental search and replace" width="800" />
  <br><em>Live match highlighting as you type the substitution pattern</em>
</p>

### Cursor, status bar and gutter

A GLSL difference-blend shader draws the cursor over Godot's native caret, so it
stays readable on any theme. Four shapes: block in Normal and Visual, beam in
Insert, underline in Replace, and a half block while a delete, change, yank or
case operator is pending. Each mode has its own colour, and a pending operator
rotates the cursor's hue, so a waiting `d`, `c`, `y`, `>` and `gU` each look
different. Blink and line highlighting come from Godot's own settings under
`text_editor/appearance/caret/`, not from GodotVim.

The status bar is a floating overlay at the bottom right: mode, command line,
messages, a recording indicator, the pending command (`d2` while it waits for a
motion) and pending mapping keys. The line-number column has four modes and
defaults to Hybrid; only the numbers change, so Godot's breakpoint and fold
gutters stay as they are. `:set nu` and `:set rnu` change it in the current
editor only. Yanked text flashes for 150 ms by default.

[Cursor](docs/REFERENCE.md#custom-cursor) ·
[Status bar](docs/REFERENCE.md#status-bar) ·
[Line numbers](docs/REFERENCE.md#line-numbers)

### Locked down by default

GodotVim is a native extension, so it ships restrictive:

- Shell execution is **Disabled**. `:!` is blocked until you turn it on.
- File access is **ProjectOnly**. `:w`, `:r` and `:e` stay inside `res://` and `user://`.
- A `.godot-vimrc` committed to the project is **Sandboxed**. Each command is
  judged as it will run, against an allowlist: most `set` and `setlocal`
  options (not the `shell*` and `*prg` options, `langmap` or `langremap`),
  `filetype` lines, `let mapleader`, the `noremap` forms, `unmap`, `echo`,
  `panelunmap`, `panelmap preset`, and `panelmap` lines targeting a registered `godotvim.*`
  action. A mapping passes only when everything its keys can run would: no
  shell, `:source`, `:normal`, register, `<expr>`, write to a named file,
  editor shortcut or GodotVim command such as `:run`. Everything else,
  including the recursive `map` forms, is refused and listed in Output with
  its line and reason; the file is never changed. A `user://.godot-vimrc` is
  trusted, though no vimrc runs editor commands such as `:w` or `:!`.

All three are settings, and a project cannot change them through its Editor
Settings overrides. [Security](docs/REFERENCE.md#security)


## Configuration

Run `:mkvimrc` to write a starter `res://.godot-vimrc`, or copy
[`.godot-vimrc.example`](.godot-vimrc.example) to your project root and edit it:

```vim
let mapleader = " "
set timeoutlen=500

nnoremap <Leader>w :save<CR>
inoremap jk <Esc>
vnoremap < <gv
vnoremap > >gv

" Keys outside the script editor: turn on the shipped set, then change it.
panelmap preset
panelunmap dock j
panelmap <physical> dock n godotvim.item.next
```

**After editing the file by hand, run `:source`.** There is no file watcher.
Saving in your editor does not reload the config. The `:mappings` dialog is the
only thing that applies changes on its own. `:source` re-reads the whole file
from disk, so save it first if it is open in the script editor. Mappings,
abbreviations and the leader are rebuilt from the file, as after a restart: one
you deleted is gone, and so is one you made with `:map` since. An option you
deleted keeps its value until you restart or `:set` it back, as in Vim. A line
that fails is listed in Output and `:messages` with its line number, and the
status bar counts them. Wrap lines meant only for Vim in `if !has('godot')` …
`endif`.

Exactly one config file is read, and the first one found wins:

1. **Editor Settings > Plugins > Godot Vim > Mapping > Config File Path**, if you set it
2. `res://.godot-vimrc`, committed with the project
3. `user://.godot-vimrc`, yours alone, in the project's user data folder

They do not layer. If `res://.godot-vimrc` exists, `user://.godot-vimrc` is never
read, unless **Security > Project Vimrc** is `Disabled`, which skips the project
file. `user://` is not shared between projects: Godot names that folder after the
project (**Project Settings > Application > Config > Name**), so two projects
share it only when they have the same name. For one vimrc in every project, set
Config File Path.

Twenty presets ship disabled, among them `jk` for Escape and `<Space>w` for
`:save`. Toggle them from `:mappings`, or uncomment them in the file.

[Config syntax](docs/REFERENCE.md#godot-vimrc-syntax) ·
[Panel bindings](docs/REFERENCE.md#panel-key-bindings-panelmap) ·
[Presets](docs/REFERENCE.md#preset-mappings) ·
[All settings](docs/REFERENCE.md#settings)

<p align="center">
  <img src="media/mappings.gif" alt="Mappings dialog" width="800" />
  <br><em>Toggling presets and editing mappings with :mappings</em>
</p>

## Building from source

With a stable Rust toolchain on Linux, macOS or Windows:

```bash
git clone --depth 1 https://github.com/hmdfrds/godot-vim
cd godot-vim
./scripts/assemble-addon.sh
```

That builds the library and writes a ready-to-copy `dist/addons/godot_vim/`.
It is the same script the release workflow runs, so what you get is what a
release contains. What to expect from the build, and the per-platform notes,
are in [docs/BUILDING.md](docs/BUILDING.md).

## Troubleshooting

Settings live under **Editor Settings > Plugins > Godot Vim** (turn on **Advanced Settings** at the top of the dialog to see them).

| Problem | What to check |
|---------|---------------|
| The plugin is not in the plugin list | `addons/godot_vim/` must hold `plugin.cfg`, `godot_vim.gdextension`, and `bin/` with the library for your platform. Release zips include it; a git clone does not. If `addons/` is missing entirely after an asset library install, **Ignore asset root** was unchecked. |
| No keys work at all | **Enabled** must be `true`. It is a per-user editor setting, so it applies to every project you open with this installation, and **Project Settings > Plugins** is what turns the plugin off for one project only. **Cursor > Enabled** is a different setting and only affects the cursor overlay. |
| One key does nothing, or does Godot's action | Check **Input > Passthrough Keys**: a key listed there goes to Godot on purpose, in the script editor only, not in docks. A shortcut you assigned in Editor Settings > Shortcuts goes to Godot too. `:vimdebug trace` prints where each of the last 512 keys went. See [Which side gets a key](docs/REFERENCE.md#which-side-gets-a-key). |
| Typing in Insert mode goes wrong | Please [report it](https://github.com/hmdfrds/godot-vim/issues) with the output of `:vimdebug trace`, run right after it happens: it lists the last 512 keys and where each one went. |
| `u` or Ctrl+Z goes to the wrong text | Run `:vimdebug godotundo` and copy the line it shows into a [report](https://github.com/hmdfrds/godot-vim/issues). `:vimdebug godotundo off` brings back the Ctrl+Z of 2.0 until you close the editor. See [When undo goes wrong](docs/REFERENCE.md#when-undo-goes-wrong). |
| A key works on QWERTY but not for you | Layout matters. In `panelmap` lines the `<physical>` flag matches the US-QWERTY key position; without it the binding follows the character your layout produces. Several past defects reproduced only on Colemak, Dvorak or AZERTY. |
| A dock or panel key does nothing | Panel keys are off until the active vimrc has the line `panelmap preset` (or **Panel keys** is ticked in `:mappings`); `:panelmap` ends with `panel preset: on` or `off`. Ctrl+h/j/k/l move between panels from Normal mode only. Run `:panelmap` with no argument from the editor. It lists every live binding by surface (`dock`, `dock.filesystem`, `panel`, and so on) plus every config line that was rejected and why. Find [the surface your dock is](docs/REFERENCE.md#surfaces-and-why-deeper-wins) and check the key is bound there. `:` only works in the script editor, because the command line is part of it, so `:panelmap {key}` answers for the script editor, not for the dock. |
| A `panelmap` line looks ignored | `:panelmap` with no argument lists every live binding plus every config line that was rejected and why. If yours is not listed, it was refused at load (Output, `E48`), came from a file other than the active config (counted in the status bar), or its verb is misspelled (`panelmp` is never claimed as a panel line). Set **Log Level** to `Warn` to watch rejections as the file loads. |
| `.godot-vimrc` is not loading | Only one file is read. If **Mapping > Config File Path** is set it wins, and your `res://.godot-vimrc` is never seen. If **Security > Project Vimrc** is `Disabled`, `res://.godot-vimrc` is skipped and your `user://.godot-vimrc` is read instead; `:source res://.godot-vimrc` says why it refuses. After a hand edit, run `:source`. |
| Lines in a committed config do nothing | Output lists the first 100 refused commands and errors of a load with their lines and reasons (`E48: Not allowed in sandbox`) and counts the rest. Under the default `Sandbox` policy a `res://.godot-vimrc` runs only commands on its allowlist; the recursive `map`, `nmap`, `vmap`, `imap`, `omap` and `cmap` forms are refused whatever they map to, and so are mappings to GodotVim's own commands such as `:run` or `:save`. Use the `noremap` forms, or put the lines in your own vimrc (Mapping > Config File Path, or `user://.godot-vimrc` when the project has none), or set **Security > Project Vimrc** to `Trusted` for a project you trust. |
| Lines break by themselves while typing | By default nothing breaks: **Editor > Textwidth** is `0`, as in Vim (filter for `textwidth` in Editor Settings; it shows as **Textwidth** under **Godot Vim > Editor**). With a width set, only comments wrap in GDScript, shaders and C#, with their `#`, `##`, `//` or `///` leader, and code never does; JSON, `.cfg`, YAML and XML values never wrap; Markdown, `.txt` and TOML files wrap as prose, as in Vim, and so does a file with no filetype, such as a `.log`. That comes from the [filetype plugins](docs/REFERENCE.md#filetype-plugins). If code still wraps in one script, it has `t` in its own `formatoptions`: from a `:setlocal fo+=t` or `:set fo+=t` run in it, or from a vimrc `set fo+=t` sourced again (`:source`, or saving key mappings) while it was the current script. `:setlocal fo-=t` fixes that script. Also check whether **Editor > Filetype Plugin** is off. A vimrc `set fo+=t` alone does not make code wrap at startup, because the plugins drop `t` per script. Set Textwidth to `0` to stop all wrapping, or use `:set fo-=t` / `:setlocal fo-=t` the Vim way. `gq` still formats, at 79 columns when the width is `0`. |
| Clipboard does not sync | Turn on **Editor > Clipboard Enabled**; it is off by default. With it on, plain `y` and `p` use the system clipboard too. `"+y` and `"+p` reach it either way. |
| The cursor does not render | The overlay uses a GLSL shader. Set **Cursor > Enabled** to `false` to fall back to Godot's native caret. |
| macOS: held keys do not repeat | macOS's Press and Hold accent picker interferes. Run `defaults write org.godotengine.godot ApplePressAndHoldEnabled -bool false` in Terminal and restart Godot. GodotVim falls back to the physical key when macOS sends no character, but turning Press and Hold off is more reliable. |
| Vim is active in the shader editor | Intentional. GodotVim attaches to every `CodeEdit` in the editor. `:w`, `:q` and the rest run the Shader Editor's own Save and Close there, as in the script editor. In an editor no File menu of Godot's saves, such as an addon's, `:w` stops with `E382`. |
| A headless `godot --import` of a fresh checkout crashes on exit (signal 11, exit code 134) | A Godot bug that hits any GDExtension that registers classes ([godotengine/godot#111048](https://github.com/godotengine/godot/issues/111048)). When a project has no `.godot/` folder yet, the first scan loads the extension, and Godot crashes if it quits right after. The import has finished by then. Run it a second time: `.godot/extension_list.cfg` now lists the extension and Godot exits cleanly. |

**Filing a bug.** Set **Log Level** to `Debug`, reproduce the problem, and paste
the Output panel into the issue. For a key that did the wrong thing, add the
output of `:vimdebug trace`. Include your Godot version, your OS and your
keyboard layout. [docs/DEBUGGING.md](docs/DEBUGGING.md) explains the
one-line-per-keystroke log format and carries ready-made `grep` patterns, which
is usually faster than reading a long log top to bottom.

## Docs

- [docs/REFERENCE.md](docs/REFERENCE.md), every motion, command, setting and `panelmap` rule
- [docs/DEBUGGING.md](docs/DEBUGGING.md), reading a log and what to attach to a bug report
- [docs/BUILDING.md](docs/BUILDING.md), compiling the plugin yourself
- [`.godot-vimrc.example`](.godot-vimrc.example), an annotated starter config that ships with the addon
- [docs/UPGRADING.md](https://github.com/hmdfrds/godot-vim/blob/main/docs/UPGRADING.md), what changes in each release, newest first, back to v0.x

## Architecture

```
+----------------+     +----------+     +----------+
| Godot CodeEdit | <-> |  Bridge  | <-> | vim-core |
|                |     |  (gdext) |     | (Rust)   |
+----------------+     +----------+     +----------+
```

[vim-core](https://github.com/hmdfrds/vim-core) is a standalone Vim engine: pure
Rust, no Godot dependency. It turns keystrokes into `Effect` values, and this
repository applies them to Godot. `Cargo.toml` pins it by tag.

## License

[MIT](LICENSE)
