extends SceneTree

# Runs compare.gd on fixed inputs, and steps.gd on a CodeEdit of its own,
# before any case:
#   godot --headless --path <project> --script res://addons/suite_probe/self_test.gd
# Prints SELFTEST: PASS, or one SELFTEST: FAIL line per broken check.

const C := preload("compare.gd")
const S := preload("steps.gd")
const K := preload("corpus.gd")
const NAMES := {"<CR>": 1, "<Esc>": 1, "<Tab>": 1, "<lt>": 1, "<Space>": 1}

var _fails: PackedStringArray = []


func _initialize() -> void:
	_run.call_deferred()


func _run() -> void:
	_round_trip()
	_tokens()
	_modes()
	_stated()
	_vanilla()
	_digests()
	_staleness()
	_vacuity()
	_defaults()
	_opt_fields()
	_corpus()
	await _steps()
	if _fails.is_empty():
		print("SELFTEST: PASS")
		quit(0)
	else:
		for f in _fails:
			print("SELFTEST: FAIL ", f)
		quit(1)


func _check(ok: bool, what: String) -> void:
	if not ok:
		_fails.append(what)


func _round_trip() -> void:
	var observed := [0, 6]
	var stated = JSON.parse_string("[0, 6]")
	_check(C.same(observed, stated), "an int caret equals the same caret read from JSON")
	_check(not C.same([0, 6], [0, 7]), "different carets differ")
	_check(C.same(null, null) and not C.same(false, null), "false is not null")
	_check(C.same({"b": 1, "a": [true]}, {"a": [true], "b": 1.0}), "key order and number type do not matter")


func _tokens() -> void:
	_check(C.tokens("x<Esc>u", NAMES) == PackedStringArray(["x", "<Esc>", "u"]), "x<Esc>u is three keys")
	_check(C.tokens(["pri", "<wait>", "<CR>"], NAMES) == PackedStringArray(["p", "r", "i", "<wait>", "<CR>"]), "array form")
	_check(C.tokens("<C-v>jj<S-Tab>", NAMES) == PackedStringArray(["<C-v>", "j", "j", "<S-Tab>"]), "modifier chords")
	_check(C.tokens("a<b>c", NAMES) == PackedStringArray(["a", "<", "b", ">", "c"]), "<b> is typed literally")
	_check(C.tokens("<confirm><now>x<snap:typed><wait:600><set:off><reopen>", NAMES) == PackedStringArray(["<confirm>", "<now>", "x", "<snap:typed>", "<wait:600>", "<set:off>", "<reopen>"]), "harness steps")
	_check(C.tokens("a<same>b", NAMES) == PackedStringArray(["a", "<same>", "b"]), "the same-frame step")
	_check(C.tokens("<E-Down>", {"<Down>": 1}) == PackedStringArray(["<E-Down>"]), "key repeat")
	_check(C.types_plain_key(C.tokens("<Esc>u", NAMES)), "u types a plain key")
	_check(not C.types_plain_key(C.tokens("<Esc><wait>", NAMES)), "no plain key")
	var steps := "<undo><redo><select:0,1,2,3><press:1,2><S-move:1,3><C-S-release:1,3><A-click:0,0>"
	_check(C.tokens(steps, NAMES) == PackedStringArray(["<undo>", "<redo>", "<select:0,1,2,3>", "<press:1,2>", "<S-move:1,3>", "<C-S-release:1,3>", "<A-click:0,0>"]), "editor steps")
	_check(C.tokens("<press:1><select:1,2,3>", NAMES).size() == 23, "steps with missing numbers are typed literally")
	_check(C.same(C.mouse_step("<C-S-release:1,3>"), {"kind": "release", "row": 1, "col": 3, "shift": true, "ctrl": true, "alt": false}), "a mouse step reads its modifiers and cell")
	_check(C.mouse_step("<select:1,2,3,4>").is_empty() and C.same(C.select_args("<select:1,2,3,4>"), [1, 2, 3, 4]), "select reads four numbers")
	_check(C.frames(120) == 8 and C.frames(600) == 36 and C.frames(400) == 24 and C.frames(100) == 6, "ms to frames rounds up")


func _modes() -> void:
	var ok := {
		"NORMAL": "NORMAL", "INSERT": "INSERT", "V-BLOCK": "V-BLOCK", "OP-PENDING": "OP-PENDING",
		"recording @q INSERT": "INSERT", "NORMAL (3 cursors)": "NORMAL", "NORMAL  d2": "NORMAL",
		"recording @a VISUAL (2 cursors)  y": "VISUAL",
	}
	for bar in ok:
		_check(C.mode_of(bar) == ok[bar], "mode of %s" % bar)
	for bar in ["3 lines yanked", "E492: Not an editor command: x", ":set tw?", "-- INSERT --", "NORMAL extra", ""]:
		_check(C.mode_of(bar) == null, "no mode in %s" % JSON.stringify(bar))
	_check(C.mode_of(null) == null, "no bar, no mode")
	for bar in ["user://.godot-vimrc: 1 error; see Output or :messages", "user://.godot-vimrc: 1 option ignored: Godot sets indentation; see Output"]:
		_check(C.is_load_report(bar), "load report %s" % bar)
	_check(not C.is_load_report("textwidth=80"), "an option is no load report")


func _stated() -> void:
	var c := C.with_defaults({"id": "t", "keys": "x"})
	var obs := {"end": {"text": ["\tx"], "caret": [0, 1], "mode": null, "bar": "1 line yanked"}}
	var r := C.compare(c, obs, {"end": {"text": ["\tx"], "caret": [0, 1]}}, null)
	_check(r["reasons"].is_empty(), "stated text and caret pass")
	r = C.compare(c, obs, {"end": {"caret": [0, 2]}}, null)
	_check(r["reasons"].size() == 1 and str(r["reasons"][0]).begins_with("end caret: want"), "a wrong caret fails")
	r = C.compare(c, obs, {"end": {"mode": "NORMAL"}}, null)
	_check(r["reasons"].size() == 1 and str(r["reasons"][0]).contains("no mode is shown"), "a message never passes for a mode")
	r = C.compare(c, obs, {"undo": {"text": []}}, null)
	_check(r["reasons"].size() == 1 and str(r["reasons"][0]) == "undo: no such snapshot", "a missing snapshot fails")
	r = C.compare(c, {"end": {"focus": ""}}, {"end": {"closed": false}}, null)
	_check(r["reasons"].is_empty(), "closed defaults to false")
	var by := C.expected_for({"expect": {"end": {"text": ["a"], "caret": [0, 0]}}, "by_godot": {"4.5-stable": {"end": {"text": ["b"]}}}}, "4.5-stable")
	_check(C.same(by, {"end": {"text": ["b"], "caret": [0, 0]}}), "by_godot overrides one field")


func _vanilla() -> void:
	var rec := {"start": {"text": ["\t"], "caret": [0, 1], "carets": 1, "popup": false, "focus": ""},
		"end": {"text": ["\tprint()"], "caret": [0, 7], "carets": 1, "popup": false, "focus": ""}}
	var c := C.with_defaults({"id": "t", "keys": "pri", "oracle": "vanilla"})
	var obs: Dictionary = rec.duplicate(true)
	obs["end"]["mode"] = "INSERT"
	_check(C.compare(c, obs, {}, rec)["reasons"].is_empty(), "plugin equal to vanilla passes; mode is not compared")
	obs["end"]["popup"] = "print"
	var r := C.compare(c, obs, {}, rec)
	_check(r["reasons"].size() == 1 and str(r["reasons"][0]).begins_with("end popup: vanilla"), "a popup vanilla lacks fails")
	var cv := C.with_defaults({"id": "t", "keys": "pri<Esc>", "vkeys": "pri", "oracle": "vanilla"})
	_check(C.compare(cv, obs, {}, rec)["reasons"].is_empty(), "with vkeys the end snapshot is not compared")
	var cn := C.with_defaults({"id": "t", "keys": "pri", "oracle": "vanilla", "compare": ["text"]})
	_check(C.compare(cn, obs, {}, rec)["reasons"].is_empty(), "compare limits the fields")
	_check(C.compare(c, obs, {"end": {"popup": "print"}}, rec)["reasons"].is_empty(), "a stated field wins over vanilla")
	var ck := C.with_defaults({"id": "t", "keys": "qapriq@a", "vanilla_keys": "pri", "oracle": "vanilla"})
	r = C.compare(ck, obs, {}, rec)
	_check(r["reasons"].size() == 1 and str(r["reasons"][0]).begins_with("end popup: vanilla"), "with vanilla_keys the end snapshot is compared")


func _digests() -> void:
	var a := {"end": {"text": ["\tx"], "caret": [0, 1]}}
	var b := {"end": {"caret": [0.0, 1.0], "text": ["\tx"]}}
	_check(C.digest(a) == C.digest(b), "digest ignores key order and number type")
	_check(C.digest(a) != C.digest({"end": {"text": ["\ty"], "caret": [0, 1]}}), "digest follows the values")
	_check(C.digest(a).length() == 8, "digest is 8 hex digits")


func _staleness() -> void:
	var c := {"id": "t", "desc": "one", "keys": "pri", "oracle": "vanilla"}
	var h := C.case_hash(c)
	var d := c.duplicate()
	d["desc"] = "two"
	d["expect"] = {"end": {"mode": "INSERT"}}
	_check(C.case_hash(d) == h, "desc and expect do not make a recording stale")
	d = c.duplicate()
	d["keys"] = "prin"
	_check(C.case_hash(d) != h, "keys make it stale")
	d = c.duplicate()
	d["gap_ms"] = 120
	_check(C.case_hash(d) == h, "a default written out is the same case")
	d["gap_ms"] = 20
	_check(C.case_hash(d) != h, "a changed default makes it stale")
	d = c.duplicate()
	d["vkeys"] = "pr"
	_check(C.case_hash(d) != h, "vkeys replace keys")
	d = c.duplicate()
	d["keys"] = "qapriq@a"
	d["vanilla_keys"] = "pri"
	_check(C.case_hash(d) == h, "vanilla_keys replace keys")
	_check(not C.same(C.header("4.5-stable", "aa"), C.header("4.5-stable", "ab")), "the template hash is in the header")


func _vacuity() -> void:
	var toks := C.tokens("ix", NAMES)
	var same := {"start": {"text": ["\t"]}, "end": {"text": ["\t"]}}
	_check(C.vacuous({}, toks, same), "typing that changes nothing is vacuous")
	_check(not C.vacuous({"unchanged": true}, toks, same), "unchanged cases are not")
	_check(not C.vacuous({}, C.tokens("<Esc>", NAMES), same), "no plain key, not vacuous")
	_check(not C.vacuous({}, toks, {"start": {"text": ["\t"]}, "end": {"text": ["\tx"]}}), "a change is not vacuous")


func _defaults() -> void:
	var d := C.with_defaults({"id": "t", "keys": "x", "line": "\tab\n\tcd", "row": 1})
	_check(int(d["col"]) == 3 and d["file"] == "gd" and int(d["gap_ms"]) == 120, "line form defaults")
	_check(C.start_text(d) == C.HEAD + "\tab\n\tcd" + C.TAIL, "line form start text")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x"}) == "", "a minimal case is accepted")
	_check(C.check_case({"id": "t", "keys": "x"}) != "", "a case without desc is refused")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "colour": 1}) != "", "an unknown field is refused")
	_check(C.check_case({"id": "t", "keys": "x", "expect": {"end": {"txt": []}}}) != "", "an unknown snapshot field is refused")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "expect": {"end": {"top": 3}}}) == "", "top is a snapshot field")
	_check(C.check_case({"id": "t", "keys": "x", "text": "a"}) != "", "text without caret is refused")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "compare": ["dirty"], "expect": {"end": {"selection": null}}}) == "", "dirty and selection are snapshot fields")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "vkeys": "y", "vanilla_keys": "z"}) != "", "vkeys and vanilla_keys together are refused")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "vanilla_keys": "z", "expect": {"end": {"folded": []}}}) == "", "vanilla_keys and folded are known")
	_check(C.version_at_least({"major": 4, "minor": 6, "patch": 1}, "4.6"), "4.6.1 is at least 4.6")
	_check(not C.version_at_least({"major": 4, "minor": 5, "patch": 2}, "4.6"), "4.5.2 is below 4.6")


func _opt_fields() -> void:
	_check(C.opt_fields(C.with_defaults({"id": "t", "keys": "x", "expect": {"end": {"text": []}}})).is_empty(), "a case that names neither takes neither")
	_check(C.same(C.opt_fields({"compare": ["text", "selection"]}), ["selection"]), "compare names selection")
	_check(C.same(C.opt_fields({"expect": {"undone": {"dirty": false}}}), ["dirty"]), "expect names dirty")
	_check(C.same(C.opt_fields({"by_godot": {"4.5-stable": {"end": {"selection": null, "dirty": true}}}}), ["dirty", "selection"]), "by_godot names both")
	_check(C.same(C.opt_fields({"compare": ["folded"]}), ["folded"]), "compare names folded")
	var zeros := {}
	for f in C.UNDO_COUNTERS:
		zeros[f] = 0
	var c := {"id": "t", "desc": "d", "keys": "x", "expect": {"end": {"undo": zeros}}}
	_check(C.same(C.opt_fields(c), ["undo"]) and C.check_case(c) == "", "expect names undo")
	_check(not C.compare(c, {"end": {"undo": null}}, c["expect"], null)["reasons"].is_empty(), "no counters is not zero counters")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "expect": {"end": {"undo": {"label_hit": 1}}}}) != "", "undo without every counter is refused")
	_check(C.check_case({"id": "t", "desc": "d", "keys": "x", "compare": ["undo"]}) != "", "undo is not compared with vanilla")


func _corpus() -> void:
	for i in K.FIXTURES.size():
		var lines := K.lines_of(i)
		_check(not K.quiet_spots(lines).is_empty() and not K.pair_spots(lines).is_empty(), "corpus fixture %d has spots of every kind" % i)
	var a := K.new().generate()
	var b := K.new().generate()
	_check(a.size() == K.COUNT and K.COUNT <= 2000, "the corpus has COUNT sequences, at most 2000")
	_check(C.same(a, b), "the corpus is the same on every run")
	_check(C.same(K.edit_of(PackedStringArray(["a", "b", "c"]), PackedStringArray(["a", "x", "y", "c"])), [1, 1, ["x", "y"]]), "an edit keeps the rows around it")
	_check(C.same(K.edit_of(PackedStringArray(["a"]), PackedStringArray(["a"])), [1, 0, []]), "no change is an empty edit")


# The text a case's line form starts from, at row base 4.
const LIVE := "extends Node\n\n\nfunc _ready() -> void:\n\tvar alpha = 1\n\talpha += 2\n\tpass"


func _snap(st: S) -> Dictionary:
	return C.rt({"text": st.ce.text, "caret": [st.ce.get_caret_line() - st.row_base, st.ce.get_caret_column()],
		"carets": st.ce.get_caret_count(), "dirty": S.dirty(st.ce), "selection": S.selection(st.ce, st.row_base)})


# Runs tok as probe.gd does and checks it changed the snapshot.
func _step(st: S, tok: String) -> Dictionary:
	var before := _snap(st)
	var r := st.run(tok)
	_check(r["err"].is_empty(), "%s runs: %s" % [tok, r["err"]])
	for i in r["frames"].size():
		if i > 0:
			await process_frame
		for ev in r["frames"][i]:
			Input.parse_input_event(ev)
	for i in 3:
		await process_frame
	var after := _snap(st)
	if tok.begins_with("<undo") or tok.begins_with("<redo") or tok.begins_with("<select") or tok.begins_with("<click"):
		_check(not C.same(before, after), "%s changes the snapshot" % tok)
	return after


func _steps() -> void:
	# 4.8-dev starts headless at 0x0, as probe.gd notes.
	root.size = Vector2i(C.ROOT[0], C.ROOT[1])
	var ce := CodeEdit.new()
	ce.position = Vector2(40, 30)
	ce.size = Vector2(800, 500)
	ce.text = LIVE
	ce.clear_undo_history()
	ce.tag_saved_version()
	root.add_child(ce)
	for i in 5:
		await process_frame
	var st := S.new(ce, C.EDIT_LINE)
	var s0 := _snap(st)
	_check(s0["selection"] == null and s0["dirty"] == false, "a loaded text has no selection and is clean")

	var s := await _step(st, "<select:0,1,1,3>")
	_check(C.same(s["selection"], ["none", [0, 1, 1, 3]]) and C.same(s["caret"], [1, 3]), "select in the case's rows: %s" % JSON.stringify(s))

	ce.deselect()
	ce.set_caret_line(C.EDIT_LINE)
	ce.set_caret_column(1)
	ce.insert_text_at_caret("x")
	_check(S.dirty(ce), "an edit makes the text dirty")
	s = await _step(st, "<undo>")
	_check(s["text"] == LIVE and s["dirty"] == false, "undo restores the loaded text, clean: %s" % JSON.stringify(s))
	s = await _step(st, "<redo>")
	_check(str(s["text"]).contains("\txvar alpha") and s["dirty"] == true, "redo puts the edit back, dirty: %s" % JSON.stringify(s))

	_check(not Input.is_mouse_button_pressed(MOUSE_BUTTON_LEFT), "the left button starts up")
	await _step(st, "<press:0,2>")
	_check(Input.is_mouse_button_pressed(MOUSE_BUTTON_LEFT) and st.held, "the left button is down after a press")
	await _step(st, "<move:1,4>")
	_check(Input.is_mouse_button_pressed(MOUSE_BUTTON_LEFT), "the left button is down while dragging")
	s = await _step(st, "<release:1,4>")
	_check(not Input.is_mouse_button_pressed(MOUSE_BUTTON_LEFT) and not st.held, "the left button is up after a release")
	_check(ce.get_selection_origin_line() == C.EDIT_LINE and ce.get_selection_origin_column() == 2, "a drag starts its selection at the press: %s" % JSON.stringify(s))
	_check(ce.get_caret_line() == C.EDIT_LINE + 1 and ce.get_caret_column() == 4, "a drag ends its caret at the release: %s" % JSON.stringify(s))

	s = await _step(st, "<click:1,0>")
	_check(C.same(s["caret"], [1, 0]) and s["selection"] == null, "a click puts the caret there and clears the selection: %s" % JSON.stringify(s))
	s = await _step(st, "<S-click:0,3>")
	_check(C.same(s["selection"], ["pointer", [1, 0, 0, 3]]) or C.same(s["selection"], ["none", [1, 0, 0, 3]]), "a shift click selects from the caret: %s" % JSON.stringify(s))
	_check(not st.run("<click:9,0>")["err"].is_empty() and not st.run("<select:0,99,0,0>")["err"].is_empty(), "a step outside the text is refused")
	_check(S.folded(ce, C.EDIT_LINE).is_empty(), "nothing is folded at first")
	ce.line_folding = true
	ce.fold_line(C.EDIT_LINE - 1)
	_check(C.same(S.folded(ce, C.EDIT_LINE), [-1]), "a fold reads in the case's rows: %s" % JSON.stringify(S.folded(ce, C.EDIT_LINE)))
	ce.queue_free()
	await process_frame
