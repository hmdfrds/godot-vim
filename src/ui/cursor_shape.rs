//! Vim cursor overlay — animated block/beam/underline with difference-blend shader.
//!
//! Two components:
//!
//! 1. **`CursorGeometry`** + **`compute_cursor_geometry()`**: pixel-perfect cursor placement
//!    using Godot's TextServer shaped-text API for correct tab/ligature handling.
//!
//! 2. **`VimCursor`** (`Control`-based GodotClass): the visible overlay that lerps toward
//!    the target position, blinks when stationary, and uses a GLSL difference-blend shader
//!    so the cursor character is always readable against any color scheme.

use godot::classes::control::MouseFilter;
use godot::classes::{
    CanvasItem, CodeEdit, Control, Font, IControl, Panel, Shader, ShaderMaterial, StyleBoxFlat,
    TextServerManager,
};
use godot::prelude::*;

use vim_core::primitives::{CursorShape, CursorStyle, Mode, Operator};

use crate::bridge::code_edit_ext::CodeEditExt;
use crate::bridge::codec;
use crate::safety::panic_guard;
use crate::types::CharLineCol;

// ─────────────────────────────────────────────────────────────────────────────
// CursorGeometry — pixel-perfect cursor placement
// ─────────────────────────────────────────────────────────────────────────────

/// Floor for cursor width -- prevents invisible cursors on zero-width glyphs
/// (e.g. combining characters, ZWJ sequences).
const MIN_CURSOR_WIDTH: f32 = 2.0;

const BEAM_CURSOR_WIDTH: f32 = 2.0;
const UNDERLINE_CURSOR_HEIGHT: f32 = 4.0;

/// Must be above all editor content layers so the shader's screen_texture
/// sampling reads the final composited text, not an intermediate layer.
const CURSOR_Z_INDEX: i32 = 100;

/// Pixel-space cursor placement, computed from Godot's TextServer shaping.
/// Coordinates are relative to the `CodeEdit` origin, not the viewport.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CursorGeometry {
    pub(crate) pos: Vector2,
    pub(crate) height: f32,
    /// Character cell width -- the VimCursor uses this for block/underline
    /// sizing, while beam mode ignores it in favor of a fixed pixel width.
    pub(crate) width: f32,
    /// The (line, col) this geometry was computed from: the visual-mode
    /// override when present, the native caret otherwise. The same `logical`
    /// with a different `pos` means the viewport moved under a stationary
    /// caret (scroll, fold, resize), not that the caret moved.
    pub(crate) logical: (i32, i32),
}

/// Compute pixel-space cursor geometry for the overlay.
///
/// `override_pos` decouples the Vim cursor from Godot's native caret. In visual
/// mode, Godot's caret sits at the exclusive selection end, but the Vim cursor
/// must render at the engine's head position -- `override_pos` provides that.
///
/// Returns `None` when Godot's layout is incomplete (sentinel rects, zero-y on
/// non-first lines), which happens during editor initialization or when the
/// target line is folded/off-screen.
pub(crate) fn compute_cursor_geometry(
    shaped_cache: &mut ShapedTextCache,
    editor: &Gd<CodeEdit>,
    override_pos: Option<CharLineCol>,
) -> Option<CursorGeometry> {
    let line_height = editor.safe_line_height() as f32;
    let font = editor.get_theme_font("font")?;
    let font_size = editor.get_theme_font_size("font_size");
    let fallback_char_width = font.get_char_size('m' as u32, font_size).x.max(1.0);

    let (line, col) = if let Some(lc) = override_pos {
        (lc.line, lc.col)
    } else {
        (editor.get_caret_line(), editor.get_caret_column())
    };
    // chars().len() gives a UTF-32 character count, matching
    // get_caret_column()'s semantics (not byte or grapheme count).
    let line_len = editor.get_line(line).chars().len();
    // A Visual head kept from before Godot replaced the text (a reload)
    // may lie past the line's end, where Godot logs an error.
    let col = col.min(codec::usize_to_i32(line_len));

    let rect = editor.get_rect_at_line_column(line, col);
    if is_invalid_rect(rect) {
        let at_caret = (line, col) == (editor.get_caret_line(), editor.get_caret_column());
        // Godot has no rect for a line whose characters are all scrolled off
        // to the left, such as a new line's indent (text_edit.cpp
        // `last_visible_char`), but it draws the caret there.
        if at_caret && editor.is_caret_visible() {
            if let Some(y) = drawn_caret_row(shaped_cache, editor, &font, font_size, line) {
                return Some(CursorGeometry {
                    pos: Vector2::new(editor.get_caret_draw_pos().x, y),
                    height: line_height,
                    width: fallback_char_width,
                    logical: (line, col),
                });
            }
        }
        log::trace!("cursor_geom: invalid rect at line={} col={}", line, col);
        return None;
    }

    // Empty-document sentinel: all-zeros Rect2i. The cursor belongs at
    // line 0 col 0, so use get_caret_draw_pos().x for correct gutter offset.
    if is_empty_doc_rect(rect) {
        return Some(CursorGeometry {
            pos: Vector2::new(editor.get_caret_draw_pos().x, 0.0),
            height: line_height,
            width: fallback_char_width,
            logical: (line, col),
        });
    }

    let target_y = rect.position.y as f32;
    // Zero y on line > 0 means Godot hasn't laid out this line yet (e.g.
    // the editor was just added to the tree). Returning None lets the caller
    // keep the previous cursor position until layout stabilizes.
    if target_y.abs() < f32::EPSILON && line > 0 {
        log::trace!("cursor_geom: zero y for line={}", line);
        return None;
    }

    let height = {
        let h = rect.size.y as f32;
        if h > 0.1 {
            h
        } else {
            line_height
        }
    };

    let mut ctx = ShapingContext {
        shaped_cache,
        editor,
        font: &font,
        font_size,
    };

    let (target_x, width) = if override_pos.is_some() {
        // Override path: shapes the line once for both x and width.
        compute_override_x_and_width(&mut ctx, line, col, line_len, fallback_char_width)
    } else {
        // Native caret path: x from Godot's built-in draw_pos (free),
        // width from a shaped-text measurement (cached per line).
        let x = editor.get_caret_draw_pos().x;
        let w = compute_char_width_ts(&mut ctx, line, col, line_len, fallback_char_width);
        (x, w)
    };

    Some(CursorGeometry {
        pos: Vector2::new(target_x, target_y),
        height,
        width,
        logical: (line, col),
    })
}

/// Top of the caret's row, from where Godot drew the caret: `draw_pos.y` is
/// the bottom of the text, which is centred in the row.
fn drawn_caret_row(
    shaped_cache: &mut ShapedTextCache,
    editor: &Gd<CodeEdit>,
    font: &Gd<Font>,
    font_size: i32,
    line: i32,
) -> Option<f32> {
    let (rid, ts) = shaped_cache.get_or_shape(editor, font, font_size, line)?;
    let text_height = ts.shaped_text_get_size(rid).y;
    let above = ((editor.safe_line_height() as f32 - text_height) / 2.0).floor();
    let y = editor.get_caret_draw_pos().y - text_height - above;
    is_sane_coord(y).then_some(y)
}

/// Shared context for shaped-text operations, reducing repeated parameter
/// passing through the cursor geometry pipeline.
struct ShapingContext<'a> {
    shaped_cache: &'a mut ShapedTextCache,
    editor: &'a Gd<CodeEdit>,
    font: &'a Gd<Font>,
    font_size: i32,
}

/// Compute x-coordinate and character width for an override position using a
/// single shaped-text session (avoids shaping the line twice).
///
/// Two strategies for the x-coordinate depending on whether the override is on
/// the same line as the native caret:
/// - **Same line**: delta from native caret's shaped position to override col,
///   added to `get_caret_draw_pos().x`. This inherits Godot's correct gutter
///   and scroll offsets.
/// - **Different line**: absolute position via `get_rect_at_line_column(line, 0)`
///   base + shaped offset from col 0. Less accurate but the only option when
///   the native caret is on another line.
fn compute_override_x_and_width(
    ctx: &mut ShapingContext,
    line: i32,
    col: i32,
    line_len: usize,
    fallback_char_width: f32,
) -> (f32, f32) {
    let editor = ctx.editor;
    let draw_pos = editor.get_caret_draw_pos();
    let caret_line = editor.get_caret_line();
    let caret_col = editor.get_caret_column();

    // Fast path: override matches native caret, so draw_pos is exact.
    if caret_line == line && caret_col == col {
        let w = compute_char_width_ts(ctx, line, col, line_len, fallback_char_width);
        return (draw_pos.x, w);
    }

    let result = ctx
        .shaped_cache
        .get_or_shape(editor, ctx.font, ctx.font_size, line)
        .map(|(rid, ts)| {
            let x = if caret_line == line {
                // Same line: shaped delta from native caret col to target col,
                // anchored to draw_pos.x which already accounts for gutter/scroll.
                let target_x = caret_x_from_dict(&ts.shaped_text_get_carets(rid, col as i64));
                let caret_x = caret_x_from_dict(&ts.shaped_text_get_carets(rid, caret_col as i64));
                match (target_x, caret_x) {
                    (Some(tx), Some(cx)) => {
                        let result = draw_pos.x + (tx - cx);
                        if is_sane_coord(result) {
                            Some(result)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                // Different line: col-0 rect provides the pixel base, then
                // shaped offset from col 0 to target col gives the x delta.
                let base_rect = editor.get_rect_at_line_column(line, 0);
                if is_invalid_rect(base_rect) || is_empty_doc_rect(base_rect) {
                    None
                } else {
                    let base_x = base_rect.position.x as f32;
                    let col_x = caret_x_from_dict(&ts.shaped_text_get_carets(rid, col as i64));
                    let col0_x = caret_x_from_dict(&ts.shaped_text_get_carets(rid, 0));
                    match (col_x, col0_x) {
                        (Some(cx), Some(c0)) => {
                            let result = base_x + (cx - c0);
                            if is_sane_coord(result) {
                                Some(result)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
            };

            // Width: shaped delta between col and col+1.
            let width = if codec::i32_to_usize(col) < line_len {
                let col_next = caret_x_from_dict(&ts.shaped_text_get_carets(rid, (col + 1) as i64));
                let col_cur = caret_x_from_dict(&ts.shaped_text_get_carets(rid, col as i64));
                match (col_next, col_cur) {
                    (Some(nx), Some(cx)) => {
                        let w = (nx - cx).abs();
                        if is_sane_coord(w) && w >= MIN_CURSOR_WIDTH {
                            w
                        } else {
                            fallback_char_width
                        }
                    }
                    _ => fallback_char_width,
                }
            } else {
                fallback_char_width
            };

            (x, width)
        });

    let fallback_x = || -> f32 {
        let rect = editor.get_rect_at_line_column(line, col);
        if is_invalid_rect(rect) || is_empty_doc_rect(rect) {
            draw_pos.x
        } else {
            rect.position.x as f32
        }
    };

    match result {
        Some((Some(x), w)) => (x, w),
        Some((None, w)) => (fallback_x(), w),
        None => (fallback_x(), fallback_char_width),
    }
}

/// Caches a single shaped-text RID to avoid re-shaping on every keystroke.
///
/// Holds a TextServer RID for exactly one line at a time. When the cursor
/// moves to a different line, the old RID is freed and a new one shaped.
/// The TextServer `Gd` reference is kept alive to ensure the RID remains
/// valid and can be freed on invalidation or drop.
pub(crate) struct ShapedTextCache {
    /// -1 = no cached line.
    line: i32,
    rid: Rid,
    /// Kept alive so the RID can be freed. `None` when cache is empty.
    ts: Option<Gd<godot::classes::TextServer>>,
}

impl ShapedTextCache {
    pub(crate) fn new() -> Self {
        Self {
            line: -1,
            rid: Rid::new(0),
            ts: None,
        }
    }

    pub(crate) fn get_or_shape(
        &mut self,
        editor: &Gd<CodeEdit>,
        font: &Gd<Font>,
        font_size: i32,
        line: i32,
    ) -> Option<(Rid, &mut Gd<godot::classes::TextServer>)> {
        if self.line == line && self.ts.is_some() {
            let ts = self.ts.as_mut()?;
            return Some((self.rid, ts));
        }

        self.invalidate();

        let tsm = TextServerManager::singleton();
        let mut ts = tsm.get_primary_interface()?;

        let line_text = editor.get_line(line);
        let font_rids = font.get_rids();

        let rid = ts.create_shaped_text();
        ts.shaped_text_add_string(rid, &line_text, &font_rids, font_size as i64);

        let tab_size = editor.safe_tab_size();
        let space_w = font.get_char_size(' ' as u32, font_size).x;
        let tab_px = space_w * tab_size as f32;
        let tab_stops = PackedFloat32Array::from(&[tab_px]);
        ts.shaped_text_tab_align(rid, &tab_stops);

        self.line = line;
        self.rid = rid;
        self.ts = Some(ts);

        let ts_ref = self.ts.as_mut()?;
        Some((self.rid, ts_ref))
    }

    pub(crate) fn invalidate(&mut self) {
        // Guard: only free when Godot is still running, otherwise the
        // TextServer singleton is already destroyed and the call would crash.
        if self.line >= 0 && crate::safety::engine_loaded() {
            if let Some(ref mut ts) = self.ts {
                ts.free_rid(self.rid);
            }
        }
        self.line = -1;
        self.rid = Rid::new(0);
        self.ts = None;
    }
}

impl Drop for ShapedTextCache {
    fn drop(&mut self) {
        self.invalidate();
    }
}

fn shaped_text_caret_delta(
    shaped_cache: &mut ShapedTextCache,
    editor: &Gd<CodeEdit>,
    font: &Gd<Font>,
    font_size: i32,
    line: i32,
    target_col: i32,
    caret_col: i32,
) -> Option<f32> {
    let (rid, ts) = shaped_cache.get_or_shape(editor, font, font_size, line)?;
    let target_x = caret_x_from_dict(&ts.shaped_text_get_carets(rid, target_col as i64));
    let caret_x = caret_x_from_dict(&ts.shaped_text_get_carets(rid, caret_col as i64));
    Some(target_x? - caret_x?)
}

/// Extract the leading caret x from `shaped_text_get_carets()`.
///
/// Godot always inserts both `leading_rect` and `trailing_rect` keys, even
/// when no glyph boundary exists -- those zero-initialized `Rect2{}` sentinels
/// are detected by checking for zero size. Prefers leading, falls back to
/// trailing.
fn caret_x_from_dict(dict: &VarDictionary) -> Option<f32> {
    if let Some(rect) = dict.get("leading_rect") {
        let r: Rect2 = rect.try_to().ok()?;
        if r.size.x != 0.0 || r.size.y != 0.0 {
            return Some(r.position.x);
        }
    }
    if let Some(rect) = dict.get("trailing_rect") {
        let r: Rect2 = rect.try_to().ok()?;
        if r.size.x != 0.0 || r.size.y != 0.0 {
            return Some(r.position.x);
        }
    }
    log::trace!("caret_x_from_dict: no non-zero caret rect found");
    None
}

/// Shaped-text character width at `(line, col)` via col-to-col+1 delta.
/// Only used on the non-override (native caret) path; the override path
/// computes width inside `compute_override_x_and_width` to share the RID.
fn compute_char_width_ts(
    ctx: &mut ShapingContext,
    line: i32,
    col: i32,
    line_len: usize,
    fallback: f32,
) -> f32 {
    if codec::i32_to_usize(col) >= line_len {
        return fallback;
    }

    if let Some(delta) = shaped_text_caret_delta(
        ctx.shaped_cache,
        ctx.editor,
        ctx.font,
        ctx.font_size,
        line,
        col + 1,
        col,
    ) {
        let w = delta.abs();
        if is_sane_coord(w) && w >= MIN_CURSOR_WIDTH {
            return w;
        }
    }

    fallback
}

/// Godot's (-1,-1) sentinel for off-screen or not-yet-laid-out positions.
fn is_invalid_rect(rect: Rect2i) -> bool {
    rect.position.x == -1 && rect.position.y == -1
}

/// Godot's all-zeros sentinel for empty documents. Distinct from (-1,-1).
fn is_empty_doc_rect(rect: Rect2i) -> bool {
    rect.position.x == 0 && rect.position.y == 0 && rect.size.x == 0 && rect.size.y == 0
}

/// Guard against NaN/Infinity from TextServer shaped-text APIs.
fn is_sane_coord(v: f32) -> bool {
    v.is_finite() && v.abs() < 100_000.0
}

// ─────────────────────────────────────────────────────────────────────────────
// CursorColorMap — user-configurable cursor colors per Vim mode
// ─────────────────────────────────────────────────────────────────────────────

/// Per-mode cursor colors. The alpha channel of each color doubles as the
/// `base_alpha` ceiling for the blink cycle (so a semi-transparent color
/// produces a dimmer cursor at full visibility).
#[derive(Debug, Clone)]
pub(crate) struct CursorColorMap {
    pub(crate) normal: Color,
    pub(crate) insert: Color,
    pub(crate) visual: Color,
    pub(crate) replace: Color,
    pub(crate) operator: Color,
    pub(crate) command: Color,
}

impl Default for CursorColorMap {
    fn default() -> Self {
        use crate::settings::defaults;
        Self {
            normal: defaults::cursor_normal(),
            insert: defaults::cursor_insert(),
            visual: defaults::cursor_visual(),
            replace: defaults::cursor_replace(),
            operator: defaults::cursor_operator(),
            command: defaults::cursor_command(),
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Operator HSL tint — per-operator cursor color differentiation
// ─────────────────────────────────────────────────────────────────────────────

/// Returns the hue rotation in degrees for a given operator, used to
/// visually differentiate the operator-pending cursor color.
fn operator_hue_rotation(op: &Operator) -> f32 {
    match op {
        Operator::Delete => 0.0,
        Operator::Change => 120.0,
        Operator::Yank => 240.0,
        Operator::Indent | Operator::Outdent | Operator::Reindent => 60.0,
        Operator::ToggleCase
        | Operator::Uppercase
        | Operator::Lowercase
        | Operator::Rot13
        | Operator::Rot47 => 180.0,
        Operator::Format | Operator::FormatKeepCursor | Operator::Filter => 300.0,
        // Custom, Composed, CallOperatorFunc, and any future variants.
        _ => 0.0,
    }
}

/// Apply a per-operator hue shift to a base color. Converts RGB to HSL,
/// rotates the hue by the operator's assigned rotation, and converts back.
/// Alpha is preserved. Short-circuits when the rotation is zero.
fn apply_operator_hue_shift(base: Color, op: &Operator) -> Color {
    let rotation = operator_hue_rotation(op);
    if rotation == 0.0 {
        return base;
    }

    let (h, s, l) = rgb_to_hsl(base.r, base.g, base.b);
    let new_h = (h + rotation) % 360.0;
    let (r, g, b) = hsl_to_rgb(new_h, s, l);
    Color::from_rgba(r, g, b, base.a)
}

/// Standard RGB to HSL conversion.
/// R, G, B in [0, 1]. Returns H in [0, 360), S and L in [0, 1].
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;

    if (max - min).abs() < f32::EPSILON {
        // Achromatic (gray/black/white).
        return (0.0, 0.0, l);
    }

    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };

    let h = if (max - r).abs() < f32::EPSILON {
        let mut h = (g - b) / d;
        if g < b {
            h += 6.0;
        }
        h
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };

    (h * 60.0, s, l)
}

/// Standard HSL to RGB conversion.
/// H in [0, 360), S and L in [0, 1]. Returns R, G, B in [0, 1].
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s.abs() < f32::EPSILON {
        // Achromatic.
        return (l, l, l);
    }

    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let h_norm = h / 360.0;

    let r = hue_to_rgb(p, q, h_norm + 1.0 / 3.0);
    let g = hue_to_rgb(p, q, h_norm);
    let b = hue_to_rgb(p, q, h_norm - 1.0 / 3.0);

    (r, g, b)
}

/// Helper for `hsl_to_rgb`: converts a single hue sector to an RGB channel.
fn hue_to_rgb(p: f32, q: f32, t: f32) -> f32 {
    let mut t = t;
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 1.0 / 2.0 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

// ─────────────────────────────────────────────────────────────────────────────
// CursorAnimation — lerp and blink state
// ─────────────────────────────────────────────────────────────────────────────

/// Lerp + blink state, updated every `_process` frame.
struct CursorAnimation {
    target_pos: Vector2,
    current_pos: Vector2,
    /// Exponential-decay factor for `current.lerp(target, 1 - exp(-speed * dt))`.
    lerp_speed: f64,
    /// Radians/sec for `sin(blink_time)` square-wave blink.
    blink_speed: f64,
    /// Accumulated blink phase; reset on any movement to keep cursor visible
    /// during rapid keystrokes.
    blink_time: f64,
    /// False until the first `set_target` call. Prevents lerping from (0,0)
    /// to the real position on initial attach.
    positioned: bool,
    /// The (line, col) of the last geometry. A new target with the same
    /// logical position means the text moved under a stationary caret
    /// (scroll, fold, resize). That motion belongs to the text, not to the
    /// cursor, and is applied as a rigid translate rather than animated.
    last_logical: Option<(i32, i32)>,
    /// Dedup guard: skip `set_self_modulate` when alpha hasn't changed.
    last_alpha: f32,
    /// Cached from parent Control in `set_target`. Used in `_process` to
    /// hide the cursor when it extends below the visible editor rect --
    /// necessary because the screen_texture shader bypasses `clip_children`.
    cached_editor_height: f32,
}

/// How `set_target` should treat an incoming geometry. Pure, so it is
/// testable without a Godot runtime.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Retarget {
    /// The caret moved: lerp toward the new position, re-light the cursor.
    Animate,
    /// Only the viewport moved: translate both endpoints by the delta and
    /// leave blink phase alone.
    Translate,
}

impl CursorAnimation {
    /// Decide how to apply `target` for `logical`, and record `logical`.
    ///
    /// `positioned` is part of the predicate deliberately: on first attach
    /// `last_logical` is `None` and the geometry comes from the native caret
    /// rather than the visual head, so the first call must always animate
    /// (where the `!positioned` snap then lands it exactly).
    fn retarget(&mut self, target: Vector2, logical: (i32, i32)) -> Retarget {
        let viewport_only = self.positioned && self.last_logical == Some(logical);
        self.last_logical = Some(logical);
        if viewport_only {
            // Translate both endpoints by one delta, read before target_pos
            // is overwritten. An in-flight lerp keeps its remaining offset and
            // continues in the scrolled frame; an idle cursor lands exactly.
            // Deltas compose additively, so a held scroll never drifts.
            let delta = target - self.target_pos;
            self.current_pos += delta;
            self.target_pos = target;
            Retarget::Translate
        } else {
            self.target_pos = target;
            Retarget::Animate
        }
    }
}

impl Default for CursorAnimation {
    fn default() -> Self {
        use crate::settings::defaults;
        Self {
            target_pos: Vector2::ZERO,
            current_pos: Vector2::ZERO,
            lerp_speed: defaults::CURSOR_LERP_SPEED,
            // No blink until apply_settings reads from Godot's native caret_blink.
            blink_speed: 0.0,
            blink_time: 0.0,
            positioned: false,
            last_logical: None,
            last_alpha: -1.0,
            cached_editor_height: 0.0,
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// VimCursor — animated, shader-blended cursor overlay
// ─────────────────────────────────────────────────────────────────────────────

/// GLSL difference-blend: `abs(bg - fg)` makes the cursor character legible
/// against any background by inverting toward maximum contrast. The alpha
/// channel is used as a mix factor, not as transparency, so the final
/// `COLOR.a = 1.0` avoids double-blending with Godot's compositor.
const CURSOR_SHADER_CODE: &str = r#"
shader_type canvas_item;
uniform sampler2D screen_texture : hint_screen_texture, repeat_disable, filter_nearest;
void fragment() {
    vec4 bg = texture(screen_texture, SCREEN_UV);
    float a = COLOR.a;
    vec3 diff = abs(bg.rgb - COLOR.rgb);
    COLOR.rgb = mix(bg.rgb, diff, a);
    COLOR.a = 1.0;
}
"#;

/// Animated Vim cursor overlay, rendered as a `Control` with a child `Panel`.
///
/// Godot's built-in caret offers only line or block shapes with no per-mode
/// color, no animation, and no difference-blend. This overlay replaces it
/// entirely: we make the native caret transparent and drive this node from
/// `CursorGeometry` computed via TextServer shaping.
///
/// **Shape**: Block (Normal/Visual/Op-Pending), Beam (Insert), Underline (Replace).
/// **Color**: per-mode via `CursorColorMap`, with alpha used as blink ceiling.
/// **Blend**: GLSL difference shader reads `screen_texture` so the character
/// underneath is always legible regardless of color scheme.
/// **Animation**: exponential-decay lerp toward target; square-wave blink when
/// stationary.
#[derive(GodotClass)]
#[class(tool, base = Control)]
pub struct VimCursor {
    base: Base<Control>,

    /// Child Panel with difference-blend shader. Created in `ready()`.
    visual: Option<Gd<Panel>>,
    animation: CursorAnimation,

    /// Character cell dimensions from the latest `CursorGeometry`. Used to
    /// size the block/underline shapes and position the underline at the
    /// cell bottom.
    font_height: f32,
    char_width: f32,

    /// Alpha ceiling from the current mode's color. The blink cycle
    /// oscillates between 0 and this value.
    base_alpha: f32,
    cursor_shape: CursorShape,
    blink_enabled: bool,

    /// Reused across mode changes to avoid StyleBoxFlat allocation churn.
    cached_style: Option<Gd<StyleBoxFlat>>,
    color_map: CursorColorMap,
    beam_width: f32,
    underline_height: f32,
}

// ─────────────────────────────────────────────────────────────────────────────
// IControl lifecycle
// ─────────────────────────────────────────────────────────────────────────────

#[godot_api]
impl IControl for VimCursor {
    fn init(base: Base<Control>) -> Self {
        Self {
            base,
            visual: None,
            animation: CursorAnimation::default(),
            font_height: 20.0,
            char_width: 10.0,
            base_alpha: 0.5,
            cursor_shape: CursorShape::Block,
            blink_enabled: false,
            cached_style: None,
            color_map: CursorColorMap::default(),
            beam_width: BEAM_CURSOR_WIDTH,
            underline_height: UNDERLINE_CURSOR_HEIGHT,
        }
    }

    fn ready(&mut self) {
        panic_guard(
            "cursor_shape::ready",
            || {
                let mut visual = Panel::new_alloc();
                visual.set_name("CursorShape");
                visual.set_mouse_filter(MouseFilter::IGNORE);

                // Attach the difference-blend shader so the cursor inverts
                // against whatever text/background is underneath.
                let mut shader = Shader::new_gd();
                shader.set_code(CURSOR_SHADER_CODE);
                let mut material = ShaderMaterial::new_gd();
                material.set_shader(&shader);
                visual.set_material(&material.upcast::<godot::classes::Material>());

                let visual_node: Gd<godot::classes::Node> = visual.clone().upcast();
                self.base_mut().add_child(&visual_node);

                // Both the Control wrapper and the Panel child need high z-index
                // so the shader's screen_texture reads fully composited text.
                visual
                    .clone()
                    .upcast::<CanvasItem>()
                    .set_z_index(CURSOR_Z_INDEX);
                self.base()
                    .clone()
                    .upcast::<CanvasItem>()
                    .set_z_index(CURSOR_Z_INDEX);

                // Pass-through: clicks should reach the editor, not the cursor.
                self.base_mut().set_mouse_filter(MouseFilter::IGNORE);

                self.visual = Some(visual);
                self.update_visual_style(Mode::Normal);
                self.update_visual_shape();
                self.base_mut().set_process(true);
            },
            (),
        );
    }

    fn process(&mut self, delta: f64) {
        panic_guard(
            "cursor_shape::process",
            || {
                let current = self.animation.current_pos;
                let target = self.animation.target_pos;
                let dist = target - current;
                let is_moving = dist.length_squared() > 0.25;

                if is_moving {
                    // Exponential decay lerp: frame-rate independent, converges
                    // smoothly regardless of delta fluctuations.
                    let new_pos = current.lerp(
                        target,
                        (1.0 - (-self.animation.lerp_speed * delta).exp()) as f32,
                    );
                    self.animation.current_pos = new_pos;
                    self.base_mut().set_position(new_pos);
                    // Stay fully visible while moving so rapid keystrokes don't
                    // produce a flickering cursor.
                    self.animation.blink_time = 0.0;
                    self.update_alpha(1.0);
                } else {
                    // Snap to exact target to avoid sub-pixel jitter.
                    if dist.length_squared() > 0.0 {
                        self.animation.current_pos = target;
                        self.base_mut().set_position(target);
                    }

                    if self.blink_enabled {
                        self.animation.blink_time += delta * self.animation.blink_speed;
                        let blink_factor = if self.animation.blink_time.sin() >= 0.0 {
                            1.0
                        } else {
                            0.0
                        };
                        self.update_alpha(self.base_alpha * blink_factor);
                    }
                }

                // Manual clip: the screen_texture shader bypasses Godot's
                // clip_children, so we hide the cursor when it extends below
                // the editor rect (e.g. bottom dock overlap).
                if self.animation.cached_editor_height > 0.0 {
                    let cursor_bottom = self.animation.current_pos.y + self.font_height;
                    if let Some(visual) = self.visual.clone() {
                        visual
                            .upcast::<CanvasItem>()
                            .set_visible(cursor_bottom <= self.animation.cached_editor_height);
                    }
                }
            },
            (),
        );
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Public API
// ─────────────────────────────────────────────────────────────────────────────

#[godot_api]
impl VimCursor {
    /// Move the overlay to `geom`.
    ///
    /// Two kinds of motion arrive here and only one should animate. A caret
    /// move (keystroke) lerps toward the new position. A viewport move
    /// (scroll, fold, resize) leaves the caret on the same (line, col) while
    /// its pixel position shifts; that is translated rigidly in the same
    /// frame, so the cursor never trails the text it sits on.
    ///
    /// The branch lives here rather than at the call sites because scroll
    /// effects (`zz`, `zt`, `Ctrl-e`, scrolloff) mutate the viewport
    /// synchronously during dispatch, before the keystroke call site runs,
    /// while the scroll and draw signals are connected DEFERRED and fire
    /// after `_process`. So the keystroke site is the first to see post-scroll
    /// geometry, and a call-site split would still animate it. Deciding on
    /// `logical` here makes the number of call sites irrelevant.
    pub fn set_target(&mut self, geom: &CursorGeometry) {
        let target = geom.pos;
        let font_height = geom.height;
        let char_width = geom.width;

        // Written synchronously here rather than in _process, because the
        // deferred draw signal that drives most viewport moves flushes after
        // _process; deferring the translate would show one frame of smear.
        let retarget = self.animation.retarget(target, geom.logical);
        if retarget == Retarget::Translate {
            let p = self.animation.current_pos;
            self.base_mut().set_position(p);
        }

        // Cache editor height once per target update rather than every _process
        // frame (avoids get_parent + try_cast + get_rect at 60Hz).
        if let Some(parent) = self.base().get_parent() {
            if let Ok(editor) = parent.try_cast::<Control>() {
                self.animation.cached_editor_height = editor.get_rect().size.y;
            }
        }

        if self.visual.is_none() {
            log::trace!("set_target: visual not ready, deferred until after ready()");
        }

        let dims_changed = font_height != self.font_height || char_width != self.char_width;
        self.font_height = font_height;
        self.char_width = char_width;

        if !self.animation.positioned {
            self.animation.current_pos = target;
            self.base_mut().set_position(target);
            self.animation.positioned = true;
        }

        if retarget == Retarget::Animate {
            // A scroll is not a keystroke: do not re-light a blinking cursor.
            self.animation.blink_time = 0.0;
            self.update_alpha(1.0);
        }
        self.base_mut().set_process(true);

        if dims_changed {
            self.update_visual_shape();
        }
    }

    pub fn set_style(&mut self, style: CursorStyle, mode: Mode) {
        self.cursor_shape = style.shape;
        self.blink_enabled = style.blink;
        self.animation.blink_time = 0.0;
        self.update_alpha(1.0);
        self.update_visual_style(mode);
        self.update_visual_shape();
    }

    /// Takes effect on the next `set_style` call.
    pub fn set_color_map(&mut self, map: CursorColorMap) {
        self.color_map = map;
    }

    /// Skip lerp and teleport to target. Called on attach so the cursor
    /// doesn't visibly slide from (0,0).
    pub fn force_snap(&mut self) {
        let target = self.animation.target_pos;
        self.animation.current_pos = target;
        self.base_mut().set_position(target);
        self.animation.positioned = true;
    }

    pub fn set_animation(&mut self, lerp_speed: f64, blink_speed: f64) {
        self.animation.lerp_speed = lerp_speed;
        self.animation.blink_speed = blink_speed;
    }

    pub fn set_dimensions(&mut self, beam_width: f32, underline_height: f32) {
        self.beam_width = beam_width;
        self.underline_height = underline_height;
        self.update_visual_shape();
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Private helpers
// ─────────────────────────────────────────────────────────────────────────────

impl VimCursor {
    /// `visual.clone()` is a `Gd<T>` refcount bump (not a heap alloc) --
    /// idiomatic gdext for accessing a child while `&mut self` is held.
    fn update_alpha(&mut self, alpha: f32) {
        if alpha == self.animation.last_alpha {
            return;
        }
        self.animation.last_alpha = alpha;
        if let Some(mut visual) = self.visual.clone() {
            visual.set_self_modulate(Color::from_rgba(1.0, 1.0, 1.0, alpha));
        }
    }

    fn update_visual_style(&mut self, mode: Mode) {
        let Some(mut visual) = self.visual.clone() else {
            return;
        };

        let color = match mode {
            Mode::Normal => self.color_map.normal,
            Mode::Insert => self.color_map.insert,
            Mode::Visual(_) => self.color_map.visual,
            Mode::Select(_) => self.color_map.visual,
            Mode::Replace | Mode::VirtualReplace => self.color_map.replace,
            Mode::OperatorPending(ref op) => apply_operator_hue_shift(self.color_map.operator, op),
            Mode::CommandLine => self.color_map.command,
            _ => {
                log::warn!(
                    "VimCursor: unrecognized Mode variant {:?}, falling back to normal color",
                    mode
                );
                self.color_map.normal
            }
        };

        if let Some(ref mut style) = self.cached_style {
            style.set_bg_color(color);
        } else {
            let mut style = StyleBoxFlat::new_gd();
            style.set_bg_color(color);
            style.set_draw_center(true);
            style.set_border_width_all(0);
            let style_box: Gd<godot::classes::StyleBox> = style.clone().upcast();
            visual.add_theme_stylebox_override("panel", &style_box);
            self.cached_style = Some(style);
        }

        self.base_alpha = color.a;
    }

    /// Resize the Panel child to match the current shape mode and cell
    /// dimensions. Underline is positioned at `font_height - underline_height`
    /// so it sits at the cell bottom edge.
    fn update_visual_shape(&mut self) {
        let Some(mut visual) = self.visual.clone() else {
            return;
        };

        match self.cursor_shape {
            CursorShape::VerticalBar => {
                visual.set_size(Vector2::new(self.beam_width, self.font_height));
                visual.set_position(Vector2::new(0.0, 0.0));
            }
            CursorShape::HorizontalBar => {
                visual.set_size(Vector2::new(self.char_width, self.underline_height));
                visual.set_position(Vector2::new(0.0, self.font_height - self.underline_height));
            }
            CursorShape::HalfBlock => {
                let half = self.font_height / 2.0;
                visual.set_size(Vector2::new(self.char_width, half));
                visual.set_position(Vector2::new(0.0, half));
            }
            CursorShape::Block => {
                visual.set_size(Vector2::new(self.char_width, self.font_height));
                visual.set_position(Vector2::new(0.0, 0.0));
            }
            _ => {
                log::warn!(
                    "VimCursor: unrecognized CursorShape {:?}, falling back to Block",
                    self.cursor_shape
                );
                visual.set_size(Vector2::new(self.char_width, self.font_height));
                visual.set_position(Vector2::new(0.0, 0.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.02
    }

    #[test]
    fn delete_has_zero_rotation() {
        let base = Color::from_rgba(0.8, 0.2, 0.3, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Delete);
        assert_eq!(result.r, base.r);
        assert_eq!(result.g, base.g);
        assert_eq!(result.b, base.b);
        assert_eq!(result.a, base.a);
    }

    #[test]
    fn alpha_preserved() {
        let base = Color::from_rgba(1.0, 0.0, 0.0, 0.7);
        let result = apply_operator_hue_shift(base, &Operator::Yank);
        assert!(
            approx_eq(result.a, 0.7),
            "alpha was {}, expected 0.7",
            result.a
        );
    }

    #[test]
    fn change_rotates_120_degrees() {
        // Pure red + 120 degrees = pure green.
        let base = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Change);
        assert!(approx_eq(result.r, 0.0), "r was {}, expected 0.0", result.r);
        assert!(approx_eq(result.g, 1.0), "g was {}, expected 1.0", result.g);
        assert!(approx_eq(result.b, 0.0), "b was {}, expected 0.0", result.b);
    }

    #[test]
    fn yank_rotates_240_degrees() {
        // Pure red + 240 degrees = pure blue.
        let base = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Yank);
        assert!(approx_eq(result.r, 0.0), "r was {}, expected 0.0", result.r);
        assert!(approx_eq(result.g, 0.0), "g was {}, expected 0.0", result.g);
        assert!(approx_eq(result.b, 1.0), "b was {}, expected 1.0", result.b);
    }

    #[test]
    fn gray_unchanged_by_rotation() {
        let base = Color::from_rgba(0.5, 0.5, 0.5, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Change);
        assert!(approx_eq(result.r, 0.5), "r was {}, expected 0.5", result.r);
        assert!(approx_eq(result.g, 0.5), "g was {}, expected 0.5", result.g);
        assert!(approx_eq(result.b, 0.5), "b was {}, expected 0.5", result.b);
    }

    #[test]
    fn black_unchanged_by_rotation() {
        let base = Color::from_rgba(0.0, 0.0, 0.0, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Yank);
        assert!(approx_eq(result.r, 0.0), "r was {}, expected 0.0", result.r);
        assert!(approx_eq(result.g, 0.0), "g was {}, expected 0.0", result.g);
        assert!(approx_eq(result.b, 0.0), "b was {}, expected 0.0", result.b);
    }

    #[test]
    fn white_unchanged_by_rotation() {
        let base = Color::from_rgba(1.0, 1.0, 1.0, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::ToggleCase);
        assert!(approx_eq(result.r, 1.0), "r was {}, expected 1.0", result.r);
        assert!(approx_eq(result.g, 1.0), "g was {}, expected 1.0", result.g);
        assert!(approx_eq(result.b, 1.0), "b was {}, expected 1.0", result.b);
    }

    #[test]
    fn indent_rotates_60_degrees() {
        // Pure red + 60 degrees = yellow (1, 1, 0).
        let base = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Indent);
        assert!(approx_eq(result.r, 1.0), "r was {}, expected 1.0", result.r);
        assert!(approx_eq(result.g, 1.0), "g was {}, expected 1.0", result.g);
        assert!(approx_eq(result.b, 0.0), "b was {}, expected 0.0", result.b);
    }

    #[test]
    fn unknown_operator_no_rotation() {
        let base = Color::from_rgba(0.4, 0.6, 0.8, 1.0);
        let result = apply_operator_hue_shift(base, &Operator::Custom(42));
        assert_eq!(result.r, base.r);
        assert_eq!(result.g, base.g);
        assert_eq!(result.b, base.b);
        assert_eq!(result.a, base.a);
    }
}

#[cfg(test)]
const HANDLED_CURSOR_SHAPES: &[vim_core::primitives::CursorShape] = &[
    vim_core::primitives::CursorShape::Block,
    vim_core::primitives::CursorShape::VerticalBar,
    vim_core::primitives::CursorShape::HorizontalBar,
    vim_core::primitives::CursorShape::HalfBlock,
];

#[cfg(test)]
mod cursor_shape_coverage_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn cursor_shape_dispatch_covers_all_variants() {
        let handled: HashSet<_> = HANDLED_CURSOR_SHAPES.iter().copied().collect();
        let all: HashSet<_> = CursorShape::ALL.iter().copied().collect();
        let missing: Vec<_> = all.difference(&handled).collect();
        assert!(
            missing.is_empty(),
            "Unhandled CursorShape variants: {:?}",
            missing
        );
    }

    #[test]
    fn handled_cursor_shapes_has_no_duplicates() {
        let mut seen = HashSet::new();
        for kind in HANDLED_CURSOR_SHAPES {
            assert!(
                seen.insert(kind),
                "Duplicate in HANDLED_CURSOR_SHAPES: {:?}",
                kind
            );
        }
    }
}

#[cfg(test)]
const HANDLED_OPERATORS: &[vim_core::primitives::OperatorKind] = &[
    vim_core::primitives::OperatorKind::Delete,
    vim_core::primitives::OperatorKind::Change,
    vim_core::primitives::OperatorKind::Yank,
    vim_core::primitives::OperatorKind::Indent,
    vim_core::primitives::OperatorKind::Outdent,
    vim_core::primitives::OperatorKind::ToggleCase,
    vim_core::primitives::OperatorKind::Uppercase,
    vim_core::primitives::OperatorKind::Lowercase,
    vim_core::primitives::OperatorKind::Format,
    vim_core::primitives::OperatorKind::FormatKeepCursor,
    vim_core::primitives::OperatorKind::CallOperatorFunc,
    vim_core::primitives::OperatorKind::Filter,
    vim_core::primitives::OperatorKind::Reindent,
    vim_core::primitives::OperatorKind::Rot13,
    vim_core::primitives::OperatorKind::Rot47,
    vim_core::primitives::OperatorKind::Custom,
    vim_core::primitives::OperatorKind::Composed,
];

#[cfg(test)]
mod operator_coverage_tests {
    use super::*;
    use std::collections::HashSet;
    use vim_core::primitives::OperatorKind;

    #[test]
    fn operator_dispatch_covers_all_variants() {
        let handled: HashSet<_> = HANDLED_OPERATORS.iter().copied().collect();
        let all: HashSet<_> = OperatorKind::ALL.iter().copied().collect();
        let missing: Vec<_> = all.difference(&handled).collect();
        assert!(
            missing.is_empty(),
            "Unhandled OperatorKind variants: {:?}",
            missing
        );
    }

    #[test]
    fn handled_operators_has_no_duplicates() {
        let mut seen = HashSet::new();
        for kind in HANDLED_OPERATORS {
            assert!(
                seen.insert(kind),
                "Duplicate in HANDLED_OPERATORS: {:?}",
                kind
            );
        }
    }
}

#[cfg(test)]
mod retarget_tests {
    use super::*;

    fn anim(
        positioned: bool,
        current: Vector2,
        target: Vector2,
        last: Option<(i32, i32)>,
    ) -> CursorAnimation {
        CursorAnimation {
            positioned,
            current_pos: current,
            target_pos: target,
            last_logical: last,
            ..CursorAnimation::default()
        }
    }

    #[test]
    fn first_call_after_attach_always_animates() {
        // last_logical is None on attach and the geometry comes from the
        // native caret rather than the visual head; the first call must take
        // the animate branch so the !positioned snap can land it.
        let mut a = anim(false, Vector2::ZERO, Vector2::ZERO, None);
        assert_eq!(
            a.retarget(Vector2::new(100.0, 40.0), (2, 5)),
            Retarget::Animate
        );
        assert_eq!(a.last_logical, Some((2, 5)));
    }

    #[test]
    fn caret_move_animates_and_leaves_current_alone() {
        let mut a = anim(
            true,
            Vector2::new(10.0, 10.0),
            Vector2::new(10.0, 10.0),
            Some((0, 0)),
        );
        assert_eq!(
            a.retarget(Vector2::new(10.0, 30.0), (1, 0)),
            Retarget::Animate
        );
        // The lerp in _process moves current_pos; retarget must not.
        assert_eq!(a.current_pos, Vector2::new(10.0, 10.0));
        assert_eq!(a.target_pos, Vector2::new(10.0, 30.0));
    }

    #[test]
    fn same_logical_new_pos_translates_rigidly() {
        // Idle cursor (current == target). A scroll shifts the pixel position
        // of the same (line, col); both endpoints move by the delta and the
        // cursor lands exactly, no residual for _process to lerp.
        let mut a = anim(
            true,
            Vector2::new(10.0, 100.0),
            Vector2::new(10.0, 100.0),
            Some((5, 0)),
        );
        assert_eq!(
            a.retarget(Vector2::new(10.0, 60.0), (5, 0)),
            Retarget::Translate
        );
        assert_eq!(a.current_pos, Vector2::new(10.0, 60.0));
        assert_eq!(a.target_pos, Vector2::new(10.0, 60.0));
    }

    #[test]
    fn translate_preserves_an_in_flight_lerp_offset() {
        // Mid-lerp: current is 30px short of target. A scroll of -40 must
        // carry the remaining offset into the scrolled frame, not collapse it.
        let mut a = anim(
            true,
            Vector2::new(0.0, 70.0),
            Vector2::new(0.0, 100.0),
            Some((5, 0)),
        );
        assert_eq!(
            a.retarget(Vector2::new(0.0, 60.0), (5, 0)),
            Retarget::Translate
        );
        assert_eq!(a.target_pos, Vector2::new(0.0, 60.0));
        assert_eq!(a.current_pos, Vector2::new(0.0, 30.0));
        assert_eq!(a.target_pos - a.current_pos, Vector2::new(0.0, 30.0));
    }

    #[test]
    fn held_scroll_composes_without_drift() {
        let mut a = anim(
            true,
            Vector2::new(0.0, 100.0),
            Vector2::new(0.0, 100.0),
            Some((5, 0)),
        );
        for step in 1..=10 {
            let y = 100.0 - 4.0 * step as f32;
            assert_eq!(
                a.retarget(Vector2::new(0.0, y), (5, 0)),
                Retarget::Translate
            );
        }
        assert_eq!(a.current_pos, Vector2::new(0.0, 60.0));
        assert_eq!(a.target_pos, Vector2::new(0.0, 60.0));
    }

    #[test]
    fn caret_move_after_scroll_animates_again() {
        let mut a = anim(
            true,
            Vector2::new(0.0, 60.0),
            Vector2::new(0.0, 60.0),
            Some((5, 0)),
        );
        assert_eq!(
            a.retarget(Vector2::new(0.0, 80.0), (6, 0)),
            Retarget::Animate
        );
        assert_eq!(a.last_logical, Some((6, 0)));
    }
}
