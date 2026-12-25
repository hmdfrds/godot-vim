@tool
extends RefCounted

# The steps that act on the CodeEdit itself (<undo>, <redo>, <select:...>,
# the mouse) and the opt-in snapshot fields, shared by probe.gd and
# self_test.gd. Rows are in the case's numbering: row_base is added.

const C := preload("compare.gd")

var ce: CodeEdit
var row_base := 0
var held := false


func _init(edit: CodeEdit, base: int) -> void:
	ce = edit
	row_base = base


static func is_step(tok: String) -> bool:
	return tok == "<undo>" or tok == "<redo>" or tok == "<reloadclear>" or tok.begins_with("<select:") or not C.mouse_step(tok).is_empty()


static func dirty(edit: CodeEdit) -> bool:
	return edit.get_version() != edit.get_saved_version()


# [mode name, [origin_row, origin_col, caret_row, caret_col] per caret with a
# selection], or null when nothing is selected.
static func selection(edit: CodeEdit, base: int) -> Variant:
	var out: Array = [C.SELECTION_MODES[edit.get_selection_mode()]]
	for i in edit.get_caret_count():
		if edit.has_selection(i):
			out.append([edit.get_selection_origin_line(i) - base, edit.get_selection_origin_column(i),
				edit.get_caret_line(i) - base, edit.get_caret_column(i)])
	return out if out.size() > 1 else null


# The folded lines, in the case's rows.
static func folded(edit: CodeEdit, base: int) -> Array:
	var out: Array = []
	for l in edit.get_folded_lines():
		out.append(int(l) - base)
	out.sort()
	return out


# Does tok. Returns {"err": "" or why not, "frames": the mouse events to
# send through Input.parse_input_event, one array per frame}.
func run(tok: String) -> Dictionary:
	if not is_instance_valid(ce):
		return {"err": "%s after the CodeEdit was freed" % tok, "frames": []}
	if tok == "<undo>":
		# What Edit > Undo and the context menu call.
		ce.undo()
	elif tok == "<redo>":
		ce.redo()
	elif tok == "<reloadclear>":
		# text_shader_editor.cpp set_edited_code, one frame.
		ce.set_text(FileAccess.get_file_as_string("res://main.gd"))
		ce.clear_undo_history()
		ce.tag_saved_version()
	elif tok.begins_with("<select:"):
		var a := C.select_args(tok)
		var e := _cell_error(a[0], a[1])
		if e.is_empty():
			e = _cell_error(a[2], a[3])
		if not e.is_empty():
			return {"err": "%s: %s" % [tok, e], "frames": []}
		ce.select(a[0] + row_base, a[1], a[2] + row_base, a[3])
	else:
		return _mouse(tok)
	return {"err": "", "frames": []}


func _cell_error(row: int, col: int) -> String:
	var line := row + row_base
	if line < 0 or line >= ce.get_line_count():
		return "no row %d" % row
	if col > ce.get_line(line).length():
		return "row %d has no column %d" % [row, col]
	return ""


func _mouse(tok: String) -> Dictionary:
	var m := C.mouse_step(tok)
	var e := _cell_error(m["row"], m["col"])
	var at := Vector2.ZERO
	if e.is_empty():
		var r := ce.get_rect_at_line_column(m["row"] + row_base, m["col"])
		if r.position.x == -1:
			e = "row %d column %d is not on screen" % [m["row"], m["col"]]
		# The rect is the grapheme before the column, so its right edge is
		# where the caret goes (the left edge at column 0): its centre lands a
		# column early (text_edit.cpp, get_rect_at_line_column).
		var x := r.position.x if m["col"] == 0 else r.end.x
		at = ce.get_global_transform_with_canvas() * Vector2(x, r.position.y + r.size.y / 2.0)
	if not e.is_empty():
		return {"err": "%s: %s" % [tok, e], "frames": []}
	var frames := []
	match m["kind"]:
		"press":
			frames.append([_button(at, true, m)])
		"release":
			frames.append([_button(at, false, m)])
		"click":
			frames.append([_button(at, true, m)])
			frames.append([_button(at, false, m)])
		"move":
			var ev := InputEventMouseMotion.new()
			_place(ev, at, m)
			ev.button_mask = MOUSE_BUTTON_MASK_LEFT if held else 0
			frames.append([ev])
	return {"err": "", "frames": frames}


func _button(at: Vector2, pressed: bool, m: Dictionary) -> InputEventMouseButton:
	var ev := InputEventMouseButton.new()
	_place(ev, at, m)
	ev.button_index = MOUSE_BUTTON_LEFT
	ev.pressed = pressed
	ev.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
	held = pressed
	return ev


func _place(ev: InputEventMouse, at: Vector2, m: Dictionary) -> void:
	ev.position = at
	ev.global_position = at
	ev.shift_pressed = m["shift"]
	ev.ctrl_pressed = m["ctrl"]
	ev.alt_pressed = m["alt"]
