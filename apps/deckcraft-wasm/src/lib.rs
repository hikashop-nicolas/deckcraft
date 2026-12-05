//! DeckCraft's engine for a host UI that draws its own chrome: the engine's JSON commands and pointer tools, slide
//! rendering to pixels, and what an overlay needs (selection boxes, handles, caret and selected text).

use deckcraft_engine::{Session, TextSel, tools::PointerEvent};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

fn js(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

/// One presentation session: the open documents, their undo history and the active tool.
#[wasm_bindgen]
pub struct Deck {
    session: Session,
    trans: std::cell::RefCell<Option<TransitionCache>>,
}

/// The two slides of a transition, drawn once, so that each frame only composites them.
struct TransitionCache {
    old: Option<deckcraft_render::Image>,
    new: deckcraft_render::Image,
    parts: Option<deckcraft_render::SlideParts>,
    kind: String,
    option: String,
    aspect: f64,
}

/// A rendered slide: straight RGBA8 pixels.
#[wasm_bindgen]
pub struct Rendered {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[wasm_bindgen]
impl Rendered {
    #[wasm_bindgen(getter)]
    pub fn width(&self) -> u32 {
        self.width
    }
    #[wasm_bindgen(getter)]
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn take_rgba(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.rgba)
    }
}

impl Default for Deck {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl Deck {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Deck {
        Deck { session: Session::new(), trans: std::cell::RefCell::new(None) }
    }

    /// The ids and parameters of every command, one JSON array.
    pub fn commands(&self) -> String {
        let list: Vec<Value> =
            self.session.commands().iter().map(|c| json!({"id": c.id, "label": c.label, "params": c.params, "shortcut": c.shortcut})).collect();
        Value::Array(list).to_string()
    }

    /// Runs command `id` with JSON `params`; the JSON result.
    pub fn execute(&mut self, id: &str, params: &str) -> Result<String, JsError> {
        let v: Value = if params.trim().is_empty() { json!({}) } else { serde_json::from_str(params).map_err(js)? };
        self.session.execute(id, &v).map(|r| r.to_string()).map_err(js)
    }

    /// Opens a .pptx (or DeckCraft) file; the JSON the engine answers with.
    pub fn open(&mut self, name: &str, bytes: &[u8]) -> Result<String, JsError> {
        let data = base64(bytes);
        self.execute("file.openBytes", &json!({"name": name, "data": data}).to_string())
    }

    /// The presentation as .pptx bytes.
    pub fn save(&mut self) -> Result<Vec<u8>, JsError> {
        let r = self.session.execute("file.saveBytes", &json!({"format": "pptx"})).map_err(js)?;
        let text = r.get("data").and_then(Value::as_str).ok_or_else(|| js("the engine returned no data"))?;
        unbase64(text).ok_or_else(|| js("the engine's data is not base64"))
    }

    /// Adds a font (TTF, OTF or TTC) for this session's rendering.
    pub fn add_font(&mut self, bytes: &[u8]) -> Result<String, JsError> {
        self.execute("font.add", &json!({"data": base64(bytes)}).to_string())
    }

    /// Slide `index` at `scale` pixels per point; `edit` draws the editor view (placeholder prompts and outlines).
    pub fn render(&self, index: usize, scale: f64, edit: bool) -> Result<Rendered, JsError> {
        let st = self.session.doc().map_err(js)?;
        let opts = deckcraft_render::RenderOpts { scale: scale.clamp(0.05, 8.0), edit, ..Default::default() };
        let img = match st.selection.target {
            deckcraft_engine::Target::Master { master } => deckcraft_render::render_layout(&st.doc, master, None, &opts),
            deckcraft_engine::Target::Layout { master, layout } => deckcraft_render::render_layout(&st.doc, master, Some(layout), &opts),
            t @ (deckcraft_engine::Target::Handout | deckcraft_engine::Target::NotesMaster) => {
                deckcraft_engine::master_page(&st.doc, t).map(|p| deckcraft_render::render_layout(&p, 0, None, &opts)).unwrap_or_default()
            }
            _ => deckcraft_render::render_slide(&st.doc, index, &opts),
        };
        Ok(Rendered { width: img.width, height: img.height, rgba: img.to_straight() })
    }

    /// The masters and their layouts: `[{"name", "layouts": [{"name"}]}]`.
    pub fn masters(&self) -> Result<String, JsError> {
        let st = self.session.doc().map_err(js)?;
        let v: Vec<Value> = st
            .doc
            .masters
            .iter()
            .map(|m| json!({"name": m.name, "layouts": m.layouts.iter().map(|l| json!({"name": l.name})).collect::<Vec<_>>()}))
            .collect();
        Ok(Value::Array(v).to_string())
    }

    /// A layout (`layout` below zero: the master itself) as a picture, for the Slide Master view's strip.
    pub fn render_layout(&self, master: usize, layout: i32, scale: f64) -> Result<Rendered, JsError> {
        let st = self.session.doc().map_err(js)?;
        let opts = deckcraft_render::RenderOpts { scale: scale.clamp(0.05, 8.0), ..Default::default() };
        let img = deckcraft_render::render_layout(&st.doc, master, usize::try_from(layout).ok(), &opts);
        Ok(Rendered { width: img.width, height: img.height, rgba: img.to_straight() })
    }

    /// The slide's animation steps for the show: `{"steps": n, "auto": [bool], "durations": [seconds]}`. Step `i` is
    /// started by a click unless `auto[i]`.
    pub fn show_info(&self, index: usize) -> Result<String, JsError> {
        let st = self.session.doc().map_err(js)?;
        let slide = st.doc.slides.get(index).ok_or_else(|| JsError::new("no such slide"))?;
        let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
        let n = tl.steps();
        let triggers: Vec<Value> = tl
            .trigger_shapes()
            .into_iter()
            .map(|id| json!({"shape": id, "steps": tl.trigger_steps(id), "durations": (0..tl.trigger_steps(id)).map(|i| tl.trigger_step_duration(id, i)).collect::<Vec<_>>()}))
            .collect();
        Ok(json!({"steps": n, "auto": (0..n).map(|i| tl.step_is_auto(i)).collect::<Vec<_>>(), "durations": (0..n).map(|i| tl.step_duration(i)).collect::<Vec<_>>(), "triggers": triggers}).to_string())
    }

    /// Slide `index` with its animations at main step `step`, `t` seconds into it (`step` past the last step: all built).
    pub fn render_step(&self, index: usize, step: usize, t: f64, scale: f64) -> Result<Rendered, JsError> {
        self.render_show(index, step, t, "[]", scale)
    }

    /// [`Deck::render_step`] with the triggered sequences' playheads: `[{"trigger": id, "step": n, "t": seconds}]` in the
    /// order their steps were started.
    pub fn render_show(&self, index: usize, step: usize, t: f64, plays: &str, scale: f64) -> Result<Rendered, JsError> {
        let st = self.session.doc().map_err(js)?;
        let slide = st.doc.slides.get(index).ok_or_else(|| JsError::new("no such slide"))?;
        let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
        let list: Vec<Value> = serde_json::from_str(plays).unwrap_or_default();
        let plays: Vec<deckcraft_anim::TriggerPlay> = list
            .iter()
            .filter_map(|p| {
                Some(deckcraft_anim::TriggerPlay {
                    trigger: deckcraft_model::ShapeId(p.get("trigger")?.as_u64()? as u32),
                    step: p.get("step")?.as_u64()? as usize,
                    t: p.get("t")?.as_f64()?,
                })
            })
            .collect();
        let stamps: Vec<deckcraft_anim::StepStamp> =
            plays.iter().enumerate().map(|(i, p)| deckcraft_anim::StepStamp { trigger: p.trigger, step: p.step, at: i as u64 }).collect();
        let state = |id: deckcraft_model::ShapeId| shape_state(&tl, id, step, t, &plays, &stamps);
        let opts = deckcraft_render::RenderOpts { scale: scale.clamp(0.05, 8.0), state: Some(&state), ..Default::default() };
        let img = deckcraft_render::render_slide(&st.doc, index, &opts);
        Ok(Rendered { width: img.width, height: img.height, rgba: img.to_straight() })
    }

    /// Draws the slides of slide `index`'s transition once; [`Deck::transition_frame`] then gives the frames quickly. False
    /// for a transition drawn shape by shape (morph), which only [`Deck::render_transition`] can give.
    pub fn transition_begin(&self, index: usize, scale: f64) -> Result<bool, JsError> {
        let st = self.session.doc().map_err(js)?;
        let slide = st.doc.slides.get(index).ok_or_else(|| JsError::new("no such slide"))?;
        let plain = deckcraft_render::RenderOpts { scale: scale.clamp(0.05, 8.0), ..Default::default() };
        let (kind, option) = slide.transition.as_ref().map(|tr| (tr.kind.clone(), tr.option.clone())).unwrap_or(("none".into(), String::new()));
        if kind == "morph" {
            *self.trans.borrow_mut() = None;
            return Ok(false);
        }
        let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
        let state = |id: deckcraft_model::ShapeId| shape_state(&tl, id, 0, 0.0, &[], &[]);
        let fresh = deckcraft_render::RenderOpts { scale: plain.scale, state: Some(&state), ..Default::default() };
        let new = deckcraft_render::render_slide(&st.doc, index, &fresh);
        let prev = index.checked_sub(1).filter(|i| st.doc.slides.get(*i).is_some());
        let old = prev.map(|i| deckcraft_render::render_slide(&st.doc, i, &plain));
        let parts = deckcraft_render::uses_slide_parts(&kind, &option).then(|| deckcraft_render::SlideParts::render(&st.doc, prev, index, &plain));
        let aspect = st.doc.slide_size.width / st.doc.slide_size.height.max(1.0);
        *self.trans.borrow_mut() = Some(TransitionCache { old, new, parts, kind, option, aspect });
        Ok(true)
    }

    /// One frame (progress `t`, 0 to 1) of the transition prepared by [`Deck::transition_begin`].
    pub fn transition_frame(&self, t: f64) -> Result<Rendered, JsError> {
        let cache = self.trans.borrow();
        let c = cache.as_ref().ok_or_else(|| JsError::new("no transition prepared"))?;
        let img = deckcraft_render::composite_transition(
            c.old.as_ref(),
            &c.new,
            c.parts.as_ref(),
            &deckcraft_render::transition_frame(&c.kind, &c.option, t.clamp(0.0, 1.0), c.aspect),
        );
        Ok(Rendered { width: img.width, height: img.height, rgba: img.to_straight() })
    }

    /// The pictures [`Deck::transition_mesh`] draws from, by slot: 0 old, 1 new, 2 old background, 3 new background, 4 old
    /// contents, 5 new contents. None when the slot is not used.
    pub fn transition_texture(&self, slot: u32) -> Option<Rendered> {
        let cache = self.trans.borrow();
        let c = cache.as_ref()?;
        let img = match slot {
            0 => c.old.as_ref(),
            1 => Some(&c.new),
            2 => c.parts.as_ref()?.old_back.as_ref(),
            3 => Some(&c.parts.as_ref()?.new_back),
            4 => c.parts.as_ref()?.old_content.as_ref(),
            5 => Some(&c.parts.as_ref()?.new_content),
            _ => None,
        }?;
        Some(Rendered { width: img.width, height: img.height, rgba: img.to_straight() })
    }

    /// The triangles of the transition at progress `t`, for a GPU to draw: per triangle a texture slot (6 black, 7 white, as
    /// [`Deck::transition_texture`] otherwise) then three vertices of x, y (0 to 1, y down), u, v and opacity.
    pub fn transition_mesh(&self, t: f64) -> Result<Vec<f32>, JsError> {
        use deckcraft_anim::Source;
        let cache = self.trans.borrow();
        let c = cache.as_ref().ok_or_else(|| JsError::new("no transition prepared"))?;
        let mut out = Vec::new();
        for l in deckcraft_render::transition_frame(&c.kind, &c.option, t.clamp(0.0, 1.0), c.aspect) {
            if !(l.alpha.is_finite() && l.alpha > 0.0) {
                continue;
            }
            let src = match (l.source.is_part(), c.parts.as_ref()) {
                (true, None) => match l.source.whole() {
                    Some(s) => s,
                    None => continue,
                },
                _ => l.source,
            };
            let slot = match (src, c.parts.as_ref()) {
                (Source::Old, _) => {
                    if c.old.is_some() {
                        0.0
                    } else {
                        6.0
                    }
                }
                (Source::New, _) => 1.0,
                (Source::Black, _) => 6.0,
                (Source::White, _) => 7.0,
                (Source::OldBack, Some(p)) => {
                    if p.old_back.is_some() {
                        2.0
                    } else {
                        6.0
                    }
                }
                (Source::NewBack, Some(_)) => 3.0,
                (Source::OldContent, Some(p)) => {
                    if p.old_content.is_some() {
                        4.0
                    } else {
                        continue;
                    }
                }
                (Source::NewContent, Some(_)) => 5.0,
                (_, None) => continue,
            };
            let (verts, tris) = deckcraft_anim::layer_mesh(&l);
            for tri in tris {
                let (Some(a), Some(b), Some(d)) = (verts.get(tri[0] as usize), verts.get(tri[1] as usize), verts.get(tri[2] as usize)) else {
                    continue;
                };
                out.push(slot);
                for v in [a, b, d] {
                    let al = if v.a.is_finite() { v.a.clamp(0.0, 1.0) } else { 0.0 };
                    out.extend([v.pos[0] as f32, v.pos[1] as f32, v.uv[0] as f32, v.uv[1] as f32, al as f32]);
                }
            }
        }
        Ok(out)
    }

    /// The frame of slide `index`'s transition at progress `t` (0 to 1): the previous slide, as it was left, going out, and this
    /// one coming in with its animations not yet played.
    pub fn render_transition(&self, index: usize, t: f64, scale: f64) -> Result<Rendered, JsError> {
        let st = self.session.doc().map_err(js)?;
        let slide = st.doc.slides.get(index).ok_or_else(|| JsError::new("no such slide"))?;
        let plain = deckcraft_render::RenderOpts { scale: scale.clamp(0.05, 8.0), ..Default::default() };
        let (kind, option) = slide.transition.as_ref().map(|tr| (tr.kind.clone(), tr.option.clone())).unwrap_or(("none".into(), String::new()));
        if kind == "morph" {
            let img = deckcraft_render::render_transition(&st.doc, index, t, &plain);
            return Ok(Rendered { width: img.width, height: img.height, rgba: img.to_straight() });
        }
        let tl = deckcraft_anim::Timeline::new(slide, st.doc.slide_size.width, st.doc.slide_size.height);
        let state = |id: deckcraft_model::ShapeId| shape_state(&tl, id, 0, 0.0, &[], &[]);
        let fresh = deckcraft_render::RenderOpts { scale: plain.scale, state: Some(&state), ..Default::default() };
        let new = deckcraft_render::render_slide(&st.doc, index, &fresh);
        let prev = index.checked_sub(1).filter(|i| st.doc.slides.get(*i).is_some());
        let old = prev.map(|i| deckcraft_render::render_slide(&st.doc, i, &plain));
        let parts = deckcraft_render::uses_slide_parts(&kind, &option).then(|| deckcraft_render::SlideParts::render(&st.doc, prev, index, &plain));
        let aspect = st.doc.slide_size.width / st.doc.slide_size.height.max(1.0);
        let img = deckcraft_render::composite_transition(
            old.as_ref(),
            &new,
            parts.as_ref(),
            &deckcraft_render::transition_frame(&kind, &option, t, aspect),
        );
        Ok(Rendered { width: img.width, height: img.height, rgba: img.to_straight() })
    }

    /// The presentation as a PDF (`params` as for `file.export` with `format: "pdf"`: layout, perPage, slides, ...).
    pub fn export_pdf(&self, params: &str) -> Result<Vec<u8>, JsError> {
        let p: Value = serde_json::from_str(params).map_err(js)?;
        let st = self.session.doc().map_err(js)?;
        deckcraft_engine::cmd::file::pdf_bytes(&st.doc, &p).map_err(js)
    }

    /// Slide `index` as a PNG at `scale` pixels per point.
    pub fn export_png(&self, index: usize, scale: f64) -> Result<Vec<u8>, JsError> {
        let st = self.session.doc().map_err(js)?;
        if index >= st.doc.slides.len() {
            return Err(JsError::new("no such slide"));
        }
        let scale = deckcraft_engine::cmd::file::image_scale(&st.doc, scale);
        let img = deckcraft_render::render_slide(&st.doc, index, &deckcraft_render::RenderOpts { scale, ..Default::default() });
        Ok(img.to_png_at(deckcraft_render::dpi_for_scale(scale)))
    }

    /// Picks the pointer tool: `{"kind":"select"}`, `{"kind":"shape","preset":"rect"}`, `{"kind":"textBox"}` or an ink tool.
    pub fn set_tool(&mut self, tool: &str) -> Result<(), JsError> {
        let kind: deckcraft_engine::tools::ToolKind = serde_json::from_str(tool).map_err(js)?;
        self.session.set_tool(kind);
        Ok(())
    }

    /// A pointer event (see the engine's `PointerEvent`) in slide points; what the tool did.
    pub fn pointer(&mut self, event: &str) -> Result<String, JsError> {
        let ev: PointerEvent = serde_json::from_str(event).map_err(js)?;
        self.session.pointer(ev).map(|r| r.to_string()).map_err(js)
    }

    /// What the point `(x, y)` hits, with a hit tolerance of `tol` points.
    pub fn hit(&self, x: f64, y: f64, tol: f64) -> String {
        serde_json::to_string(&self.session.hit_test(deckcraft_geom::Point::new(x, y), tol)).unwrap_or_else(|_| "null".into())
    }

    /// Everything the host draws over the slide, as JSON: the slide's index and size, the selection (boxes, handles),
    /// the text being edited (caret, selected text) and the document's state.
    pub fn overlay(&self) -> String {
        overlay(&self.session).to_string()
    }
}

fn shape_state(
    tl: &deckcraft_anim::Timeline,
    id: deckcraft_model::ShapeId,
    step: usize,
    t: f64,
    plays: &[deckcraft_anim::TriggerPlay],
    stamps: &[deckcraft_anim::StepStamp],
) -> deckcraft_render::ShapeState {
    let a = tl.state_ordered(id, None, step, t, plays, stamps);
    deckcraft_render::ShapeState {
        visible: a.visible,
        opacity: a.opacity,
        offset: deckcraft_geom::Vec2::new(a.offset_x, a.offset_y),
        scale: (a.scale_x, a.scale_y),
        rotate: a.rotate,
        clip: a.clip,
        tint: a.tint,
        paras: tl
            .paragraph_targets(id)
            .into_iter()
            .map(|p| {
                let a = tl.state(id, Some(p), step, t);
                (p, deckcraft_render::ParaState { visible: a.visible, opacity: a.opacity, offset: deckcraft_geom::Vec2::new(a.offset_x, a.offset_y) })
            })
            .collect(),
    }
}

fn overlay(s: &Session) -> Value {
    let Ok(st) = s.doc() else { return json!({"open": false}) };
    let size = deckcraft_engine::page_size(st);
    let boxes: Vec<Value> = st
        .selection
        .shapes
        .iter()
        .filter_map(|id| st.shape(*id))
        .map(|sh| {
            let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
            let (pts, rot) = deckcraft_engine::tools::box_handles(&x);
            let a = x.affine();
            let corners: Vec<[f64; 2]> = [(0.0, 0.0), (x.w, 0.0), (x.w, x.h), (0.0, x.h)]
                .iter()
                .map(|(px, py)| {
                    let q = a * deckcraft_geom::Point::new(*px, *py);
                    [q.x, q.y]
                })
                .collect();
            json!({
                "id": sh.id,
                "x": x.x, "y": x.y, "w": x.w, "h": x.h, "rot": x.rot,
                "locked": sh.locked,
                "line": sh.is_line(),
                "handles": pts.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>(),
                "rotate": [rot.x, rot.y],
                "corners": corners,
            })
        })
        .collect();
    // The selected table cells as one box (slide points): [x, y, w, h].
    let cells = st.selection.cells.and_then(|(id, (r0, c0), (r1, c1))| {
        let sh = st.shape(id)?;
        let deckcraft_model::ShapeKind::Table(t) = &sh.kind else { return None };
        let x = deckcraft_engine::cmd::xfrm_of(&st.doc, &st.selection, sh);
        let heights = deckcraft_engine::cmd::table_drawn_heights(&st.doc, &st.selection, t);
        let (ra, rb) = (r0.min(r1), r0.max(r1));
        let (ca, cb) = (c0.min(c1), c0.max(c1));
        let left = x.x + t.cols.iter().take(ca).sum::<f64>();
        let top = x.y + heights.iter().take(ra).sum::<f64>();
        let w = t.cols.iter().skip(ca).take(cb - ca + 1).sum::<f64>();
        let h = heights.iter().skip(ra).take(rb - ra + 1).sum::<f64>();
        Some(json!([left, top, w, h]))
    });
    json!({
        "open": true,
        "cells": cells,
        "cellRange": st.selection.cells.map(|(_, a, b)| json!([a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)])),
        "target": serde_json::to_value(st.selection.target).unwrap_or_default(),
        "title": st.title(),
        "dirty": st.is_dirty(),
        "revision": st.revision,
        "slide": st.selection.slide,
        "slides": st.doc.slides.len(),
        "width": size.width,
        "height": size.height,
        "selection": boxes,
        "text": text_overlay(st),
        "canUndo": !st.history.undo.is_empty(),
        "canRedo": !st.history.redo.is_empty(),
        "missingFonts": st.missing_fonts,
    })
}

fn text_overlay(st: &deckcraft_engine::DocState) -> Value {
    let Some(t) = st.selection.text.as_ref() else { return Value::Null };
    let caret = deckcraft_engine::cmd::text::layout::caret_line(st, t).map(|(a, b)| json!([[a.x, a.y], [b.x, b.y]]));
    let rects: Vec<Value> = selected_rects(st, t);
    json!({"shape": t.shape, "caret": caret, "rects": rects, "anchor": [t.anchor.0, t.anchor.1], "end": [t.caret.0, t.caret.1]})
}

fn selected_rects(st: &deckcraft_engine::DocState, t: &TextSel) -> Vec<Value> {
    if !t.is_range() {
        return Vec::new();
    }
    let Some((layout, to_slide)) = deckcraft_engine::cmd::text::layout::text_frame(st, t) else { return Vec::new() };
    let a = deckcraft_text::Pos { para: t.anchor.0, ch: t.anchor.1 };
    let b = deckcraft_text::Pos { para: t.caret.0, ch: t.caret.1 };
    layout
        .selection_rects(a, b)
        .iter()
        .map(|r| {
            let p = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| to_slide * deckcraft_geom::Point::new(x, y));
            json!(p.iter().map(|q| [q.x, q.y]).collect::<Vec<_>>())
        })
        .collect()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in text.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=') {
        let v = B64.iter().position(|c| *c == b)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}
