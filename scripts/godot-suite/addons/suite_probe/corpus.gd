@tool
extends RefCounted

# The vanilla typing corpus: key sequences over a few fixture texts, made
# from a fixed seed with a generator of its own, so every Godot version gets
# the same sequences. probe.gd types them into the script editor and records
# what vanilla Godot made of each.

const FORMAT := 1
const SEED := 20261206
const COUNT := 2000
# The first BASE sequences keep the five kinds below; the rest type over a
# selection, Backspace or Delete a selection, Home, and Godot's own new line
# below and above (Ctrl+Enter, Ctrl+Shift+Enter).
const BASE := 1500

# Rows and columns are absolute. "spaces" turns on indent with spaces, size 4.
const FIXTURES := [
	{"name": "tabs", "spaces": false, "text": "extends Node\n\nfunc f(a, b) -> void:\n\tif a and b:\n\t\tprint(\"a, b\") # todo: (x)\n\tvar s := 'q' + str()\n\tvar d := {\"k\": [1, 2], \"e\": []}\n\treturn"},
	{"name": "spaces", "spaces": true, "text": "func g() -> void:\n    for i in range(3):\n        pass\n    var t := \"\"\"doc\"\"\"\n    # note: f(\n    return \"\""},
	{"name": "blank", "spaces": false, "text": "var x = 1 # (\nfunc h():\n\t\n\tmatch x:\n\t\t1: pass\n\t\t_: print('')\n"},
]

const PRINT := ["(", ")", "[", "]", "{", "}", "\"", "'", "a", "x", "1", ".", ",", ":", "<Space>"]
const OPENERS := ["(", "[", "{", "\"", "'"]
const PAIRED := "()[]{}\"'"
const ENTER_RUNS := [["<CR>"], [":", "<CR>"], [":", "<CR>", "x"], ["<CR>", "<CR>"], ["(", "<CR>"], ["{", "<CR>"], ["[", "<CR>"], ["<CR>", "<BS>"], [":", "<Space>", "#", "<CR>"]]
const TABS := ["<Tab>", "<S-Tab>"]
const NEW_LINES := ["<C-CR>", "<C-S-CR>"]

var _state := SEED


func _next() -> int:
	# xorshift32, masked so it reads the same on every build.
	var x := _state
	x ^= (x << 13) & 0xFFFFFFFF
	x ^= x >> 17
	x ^= (x << 5) & 0xFFFFFFFF
	_state = x & 0xFFFFFFFF
	return _state


func _below(n: int) -> int:
	return _next() % n


func _pick(a: Array) -> Variant:
	return a[_below(a.size())]


static func lines_of(i: int) -> PackedStringArray:
	return str(FIXTURES[i]["text"]).split("\n")


# Columns inside a comment or a string on each row: [row, col] pairs.
static func quiet_spots(lines: PackedStringArray) -> Array:
	var out := []
	for r in lines.size():
		var l := lines[r]
		var quote := ""
		for c in l.length():
			var ch := l[c]
			if quote.is_empty():
				if ch == "#":
					for k in range(c + 1, l.length() + 1):
						out.append([r, k])
					break
				if ch == "\"" or ch == "'":
					quote = ch
			elif ch == quote:
				quote = ""
			else:
				out.append([r, c])
	return out


# Columns next to a bracket or a quote.
static func pair_spots(lines: PackedStringArray) -> Array:
	var out := []
	for r in lines.size():
		var l := lines[r]
		for c in l.length() + 1:
			if (c > 0 and PAIRED.contains(l[c - 1])) or (c < l.length() and PAIRED.contains(l[c])):
				out.append([r, c])
	return out


func _spot(lines: PackedStringArray) -> Array:
	var r := _below(lines.size())
	return [r, _below(lines[r].length() + 1)]


func _run(from: Array, lo: int, hi: int) -> Array:
	var out := []
	for _i in lo + _below(hi - lo + 1):
		out.append(_pick(from))
	return out


# [{"f": fixture, "at": [row, col] or [row, col, row, col] (a selection from
# the first cell to the caret), "keys": Vim notation}], COUNT of them.
func generate() -> Array:
	_state = SEED
	var out := []
	for n in BASE:
		var f := _below(FIXTURES.size())
		var lines := lines_of(f)
		var at: Array
		var keys: Array
		match n % 5:
			0:
				at = _spot(lines)
				keys = _run(PRINT, 1, 4)
			1:
				var r := _below(lines.size())
				at = [r, lines[r].length() if _below(4) > 0 else _below(lines[r].length() + 1)]
				keys = _pick(ENTER_RUNS).duplicate()
			2:
				at = _pick(quiet_spots(lines))
				keys = _run(PRINT, 1, 3)
				if _below(3) == 0:
					keys.append("<CR>")
			3:
				at = _pick(pair_spots(lines))
				keys = [_pick(OPENERS)] if _below(2) == 0 else []
				keys.append_array(_run(["<BS>", "<Del>"], 1, 2))
			4:
				var r1 := _below(lines.size())
				var r2 := mini(r1 + _below(3), lines.size() - 1)
				at = [r1, _below(lines[r1].length() + 1), r2, _below(lines[r2].length() + 1)]
				if _below(2) == 0:
					at = [at[2], at[3], at[0], at[1]]
				if _below(4) == 0:
					at = [at[2], at[3]]
				keys = _run(TABS, 1, 2)
		out.append({"f": f, "at": at, "keys": "".join(PackedStringArray(keys))})
	for n in COUNT - BASE:
		var f := _below(FIXTURES.size())
		var lines := lines_of(f)
		var at: Array
		var keys: Array
		match n % 4:
			0:
				at = _selection(lines)
				keys = _run(PRINT, 1, 2)
			1:
				at = _selection(lines)
				keys = [_pick(["<BS>", "<Del>"])]
				if _below(2) == 0:
					keys.append(_pick(PRINT))
			2:
				at = _spot(lines)
				keys = ["<Home>"] if _below(2) == 0 else ["<Home>", "<Home>"]
				keys.append(_pick(PRINT))
			3:
				var r := _below(lines.size())
				at = [r, _below(lines[r].length() + 1)]
				keys = [_pick(NEW_LINES), _pick(PRINT)]
		out.append({"f": f, "at": at, "keys": "".join(PackedStringArray(keys))})
	return out


# A selection of one to three rows, either way round, never empty.
func _selection(lines: PackedStringArray) -> Array:
	var r1 := _below(lines.size())
	var r2 := mini(r1 + _below(3), lines.size() - 1)
	var at := [r1, _below(lines[r1].length() + 1), r2, _below(lines[r2].length() + 1)]
	if at[0] == at[2] and at[1] == at[3]:
		at[3] = lines[r2].length() if at[1] == 0 else 0
	if _below(2) == 0:
		at = [at[2], at[3], at[0], at[1]]
	return at


# The rows that changed: [first row, rows replaced, the new rows].
static func edit_of(before: PackedStringArray, after: PackedStringArray) -> Array:
	var p := 0
	while p < before.size() and p < after.size() and before[p] == after[p]:
		p += 1
	var s := 0
	while s < before.size() - p and s < after.size() - p and before[before.size() - 1 - s] == after[after.size() - 1 - s]:
		s += 1
	return [p, before.size() - p - s, Array(after.slice(p, after.size() - s))]
