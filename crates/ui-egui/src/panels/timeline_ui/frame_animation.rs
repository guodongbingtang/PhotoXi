//! The horizontal timeline of an imported PSD or GIF frame animation.

use std::sync::{Arc, Weak};

use craft::theme::variant::Tone;
use craft::timeline::time::{TICKS_PER_SECOND, Tick};
use craft::timeline::ui::{TransportBar, TransportButton};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::primitives::textures::{
    LoadFailure, LoadedPicture, Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::frame::request_repaint_after;
use craft::ui::style::TypeRole;
use craft::ui::tile_grid::Tile;
use photocraft_doc::{DocId, Document};
use photocraft_io::FrameAnimation;
use photocraft_raster::Interrupt;
use serde_json::json;

use crate::PhotocraftApp;

const TICKS_PER_CENTISECOND: i64 = TICKS_PER_SECOND / 100;

#[derive(Clone, Debug)]
pub(super) struct Playback {
    document: DocId,
    animation: Weak<FrameAnimation>,
    ends_cs: Vec<u64>,
    offset_cs: u64,
    shown: Option<usize>,
}

impl Playback {
    fn new(document: DocId, animation: &Arc<FrameAnimation>) -> Self {
        let mut end = 0;
        let ends_cs = animation
            .delays()
            .map(|delay| {
                // Give zero-delay frames one centisecond of playback. Their displayed delay stays zero.
                end += u64::from(delay.max(1));
                end
            })
            .collect();
        Self { document, animation: Arc::downgrade(animation), ends_cs, offset_cs: 0, shown: None }
    }

    fn start_at(&mut self, index: usize) {
        self.offset_cs = index.checked_sub(1).and_then(|previous| self.ends_cs.get(previous)).copied().unwrap_or(0);
    }

    fn frame_at(&self, elapsed: Tick, repeat: Option<u16>) -> Option<(usize, f64)> {
        let elapsed = elapsed.0.max(0);
        let total_cs = self.offset_cs + (elapsed / TICKS_PER_CENTISECOND) as u64;
        let duration = *self.ends_cs.last()?;
        let cycle = total_cs.checked_div(duration)?;
        if repeat != Some(0) && cycle > u64::from(repeat.unwrap_or(0)) {
            return None;
        }
        let at = total_cs % duration;
        let index = self.ends_cs.partition_point(|&end| end <= at);
        let fractional = Tick(elapsed % TICKS_PER_CENTISECOND).seconds();
        let until_next = (self.ends_cs.get(index)?.saturating_sub(at) as f64 / 100.0) - fractional;
        Some((index, until_next))
    }
}

pub(super) fn body(app: &mut PhotocraftApp, ui: &mut egui::Ui, now: f64) -> bool {
    let Some(st) = app.session.active() else { return false };
    let Some(animation) = st.frame_animation() else { return false };
    let Ok(animation) = animation else {
        let _ = Notice::new(Tone::Bad, tl!("This frame animation could not be previewed.")).layout(NoticeLayout::Centred).show(ui);
        return true;
    };
    let doc = st.doc.clone();
    let source = FrameThumbnails { doc: &doc, animation, revision: crate::scratch_reads::with(st.pixel_revision) };
    let count = animation.delays().len();
    let Some(current) = st.animation_frame() else { return false };

    let state = &mut app.ui.timeline;
    let opening = state.frame_playback.as_ref().is_none_or(|p| p.document != doc.id || p.animation.as_ptr() != Arc::as_ptr(animation));
    if opening {
        state.clock.halt(Tick::ZERO);
        state.clock.set_loop(None);
        state.frame_playback = Some(Playback::new(doc.id, animation));
    }
    let Some(playback) = &mut state.frame_playback else { return true };
    let playing = state.clock.is_playing();
    let shown = if playing {
        match playback.frame_at(state.clock.position(now), animation.repeat()) {
            Some((frame, next)) => {
                request_repaint_after(ui.ctx(), next);
                frame
            }
            None => {
                state.clock.halt(Tick::ZERO);
                count.saturating_sub(1)
            }
        }
    } else {
        current
    };
    let follow = playback.shown.replace(shown) != Some(shown);
    let mut seek = None;
    let thumbnails = Thumbnails::in_context(ui.ctx(), "photocraft.animation-frame-thumbs", ThumbnailOptions::new().max_side(128));
    let env = Env::of(ui);
    let tokens = env.tokens.tokens();
    let gap = tokens.space.gap.item;
    let width = tokens.size.thumb.lg + 2.0 * tokens.space.pad.control;
    let height = width + tokens.typography.get(TypeRole::Body).line_height + tokens.typography.get(TypeRole::Caption).line_height + gap;
    let stride = width + gap;
    // Size the full strip but mount only visible tiles. An animation may have thousands of frames.
    egui::ScrollArea::horizontal().id_salt(("animation-frames", doc.id)).content_margin(egui::Margin::ZERO).auto_shrink([false, true]).show_viewport(
        ui,
        |ui, viewport| {
            let (strip, _) = ui.allocate_exact_size(egui::vec2(stride * count as f32 - gap, height), egui::Sense::hover());
            let slot = |index| egui::Rect::from_min_size(strip.min + egui::vec2(stride * index as f32, 0.0), egui::vec2(width, height));
            let first = (viewport.left() / stride).floor().max(0.0) as usize;
            let last = ((viewport.right() / stride).ceil().max(0.0) as usize).min(count);
            if follow && !(first..last).contains(&shown) {
                ui.scroll_to_rect(slot(shown), None);
            }
            for index in first..last {
                let Some(delay) = animation.delay(index) else { continue };
                let number = (index + 1).to_string();
                let duration = crate::i18n::fmt(tl!("{seconds} s"), &[("seconds", &format!("{:.2}", f64::from(delay) / 100.0))]);
                let label = crate::i18n::fmt(tl!("Frame {number}, {duration}"), &[("number", &number), ("duration", &duration)]);
                let key = (doc.id, index);
                let tile = Tile::new(number)
                    .card()
                    .id_salt(key)
                    .selected(index == shown)
                    .detail(duration)
                    .accessible_name(label)
                    .thumb(ThumbAspect::SQUARE, |cx, rect| {
                        if rect.intersects(cx.painter.clip_rect()) {
                            let ctx = cx.painter.ctx();
                            let request = ThumbRequest::for_cell(rect.width().max(rect.height()), ctx.pixels_per_point());
                            let picture = thumbnails.state(ctx, &source, &key, &request, Priority::VISIBLE);
                            thumbnails.paint(cx, rect, &picture, &ThumbPaint::default());
                        }
                    })
                    .show_at(ui, slot(index));
                if clicked(&tile.response) {
                    seek = Some(index);
                }
            }
        },
    );

    Row::new().show(ui, |ui, _| {
        let buttons = super::buttons();
        let transport = TransportBar::new(tl!("Transport"), &buttons).playing(state.clock.is_playing()).editable(false).show(ui);
        match transport.pressed {
            Some(TransportButton::PlayStop) => {
                if state.clock.is_playing() {
                    state.clock.stop(now);
                } else {
                    let start = if shown + 1 == count && animation.repeat() != Some(0) { 0 } else { shown };
                    playback.start_at(start);
                    state.clock.play(now, Tick::ZERO, 1.0, false);
                }
                ui.ctx().request_repaint();
            }
            Some(TransportButton::Custom { id, .. }) if id == "stop" => seek = Some(0),
            Some(TransportButton::StepBack) => seek = Some(shown.saturating_sub(1)),
            Some(TransportButton::StepForward) => seek = Some((shown + 1).min(count.saturating_sub(1))),
            _ => {}
        }
        let looping = match animation.repeat() {
            Some(0) => tl!("Forever").to_owned(),
            None => tl!("Once").to_owned(),
            Some(n) => crate::i18n::fmt(tl!("{n} times"), &[("n", &(u32::from(n) + 1).to_string())]),
        };
        Text::new(looping).shade(Shade::Muted).show(ui);
        let progress = crate::i18n::fmt(tl!("Frame {current} / {total}"), &[("current", &(shown + 1).to_string()), ("total", &count.to_string())]);
        Text::new(progress).shade(Shade::Muted).show(ui);
    });
    if seek.is_some() {
        state.clock.halt(Tick::ZERO);
    }
    let next = seek.unwrap_or(shown);
    if seek.is_some() || current != next {
        let _ = app.run("timeline.setFrame", json!({"frame": next}));
        ui.ctx().request_repaint();
    }
    true
}

struct FrameThumbnails<'a> {
    doc: &'a Arc<Document>,
    animation: &'a Arc<FrameAnimation>,
    revision: u64,
}

impl ThumbSource<(DocId, usize)> for FrameThumbnails<'_> {
    fn revision(&self, _: &(DocId, usize), _: &ThumbRequest) -> Revision {
        Revision::of(&(self.revision, Arc::as_ptr(self.animation) as usize))
    }

    fn render(&self, &(_, index): &(DocId, usize), request: &ThumbRequest) -> ThumbRender {
        let doc = self.doc.clone();
        let animation = self.animation.clone();
        let side = request.side;
        ThumbRender::Later(Box::new(move |cancel| {
            let cancelled = || cancel.is_cancelled();
            let ctl = Interrupt::new(&cancelled, &|_| {});
            let frame = animation.frame_document(&doc, index, &ctl).map_err(|_| LoadFailure::Unreadable)?;
            if cancel.is_cancelled() {
                return Ok(LoadedPicture::Blank);
            }
            let image = photocraft_compose::thumbnail(&frame, side);
            Ok(LoadedPicture::Image(egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.pixels)))
        }))
    }
}
