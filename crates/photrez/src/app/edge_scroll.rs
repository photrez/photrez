//! Edge auto-scroll: while a drag is live and the pointer sits within 40 px of
//! a canvas edge, pan the camera with a smoothstep ramp at 45% of the axis per
//! second. Screen-space speed, so it is zoom-independent.

use std::time::{Duration, Instant};

use gpui_kit::{Context, Pixels, Point};

use crate::state::ToolId;

use super::App;

const EDGE_ZONE: f32 = 40.;
const SPEED_FACTOR: f32 = 0.45;
const TICK: Duration = Duration::from_millis(16);
/// A stalled loop or a suspended process must not turn into a teleport when
/// it resumes. Three ticks is the most one frame may contribute.
const MAX_TICK_DT: f32 = 0.05;

fn smoothstep(t: f32) -> f32 {
    let c = t.clamp(0., 1.);
    c * c * (3. - 2. * c)
}

impl App {
    fn has_active_edge_scroll_drag(&self) -> bool {
        self.input.has_active_brush()
            || self.pending_gesture.is_some()
            || self.transform_drag.is_some()
            || self.group_transform_drag.is_some()
            || self.move_marquee.is_some()
            || self.crop_drag.is_some()
            || self.selection_move_drag.is_some()
            || self.selection_resize_drag.is_some()
    }

    /// Called on every move while a drag is live: refresh the edge cursor and
    /// start the loop when the pointer enters a zone.
    pub(crate) fn track_edge_scroll(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.edge_pointer = Some(position);
        if self.edge_scroll_active {
            return;
        }
        let generating_tool = {
            let state = self.state.read(cx);
            matches!(
                state.active_tool,
                ToolId::Brush | ToolId::Eraser | ToolId::Move | ToolId::Selection | ToolId::Crop
            )
        };
        let dragging = generating_tool && self.has_active_edge_scroll_drag();
        if !dragging || !self.in_edge_zone(position) {
            return;
        }
        self.start_edge_scroll(cx);
    }

    pub(crate) fn stop_edge_scroll(&mut self) {
        self.edge_scroll_active = false;
        self.edge_scroll_generation = self.edge_scroll_generation.wrapping_add(1);
        self.edge_pointer = None;
    }

    fn in_edge_zone(&self, position: Point<Pixels>) -> bool {
        let Some(bounds) = self.canvas_bounds.get() else {
            return false;
        };
        let local_x = f32::from(position.x) - f32::from(bounds.origin.x);
        let local_y = f32::from(position.y) - f32::from(bounds.origin.y);
        let width: f32 = bounds.size.width.into();
        let height: f32 = bounds.size.height.into();
        let dist_x = if local_x < width / 2. {
            local_x
        } else {
            width - local_x
        };
        let dist_y = if local_y < height / 2. {
            local_y
        } else {
            height - local_y
        };
        dist_x < EDGE_ZONE || dist_y < EDGE_ZONE
    }

    fn start_edge_scroll(&mut self, cx: &mut Context<Self>) {
        self.edge_scroll_active = true;
        self.edge_scroll_generation = self.edge_scroll_generation.wrapping_add(1);
        let generation = self.edge_scroll_generation;
        let task = cx.spawn(async move |weak, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor().timer(TICK).await;
                let now = Instant::now();
                let dt = (now - last).as_secs_f32();
                last = now;
                let keep_going = weak
                    .update(cx, |app, cx| app.edge_scroll_tick(generation, dt, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
        self.edge_scroll_task = Some(task);
    }

    #[cfg(test)]
    pub(crate) fn edge_scroll_active_for_test(&self) -> bool {
        self.edge_scroll_active
    }

    #[cfg(test)]
    pub(crate) fn edge_scroll_step_for_test(&mut self, dt: f32, cx: &mut Context<Self>) -> bool {
        let generation = self.edge_scroll_generation;
        self.edge_scroll_tick(generation, dt, cx)
    }

    /// One pan tick. Returns `false` when the pointer left every zone or the
    /// drag ended, which stops the loop.
    pub(crate) fn edge_scroll_tick(
        &mut self,
        generation: u64,
        dt: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        if generation != self.edge_scroll_generation || !self.edge_scroll_active {
            return false;
        }
        let dt = dt.clamp(0., MAX_TICK_DT);
        let Some(position) = self.edge_pointer else {
            self.edge_scroll_active = false;
            return false;
        };
        let dragging = self.has_active_edge_scroll_drag();
        let Some(bounds) = self.canvas_bounds.get() else {
            self.edge_scroll_active = false;
            return false;
        };
        if !dragging {
            self.edge_scroll_active = false;
            return false;
        }
        let local_x = f32::from(position.x) - f32::from(bounds.origin.x);
        let local_y = f32::from(position.y) - f32::from(bounds.origin.y);
        let width: f32 = bounds.size.width.into();
        let height: f32 = bounds.size.height.into();
        let dir_x = if local_x < width / 2. { 1. } else { -1. };
        let dir_y = if local_y < height / 2. { 1. } else { -1. };
        let dist_x = if local_x < width / 2. {
            local_x
        } else {
            width - local_x
        };
        let dist_y = if local_y < height / 2. {
            local_y
        } else {
            height - local_y
        };
        if dist_x >= EDGE_ZONE && dist_y >= EDGE_ZONE {
            self.edge_scroll_active = false;
            return false;
        }
        let t_x = smoothstep((EDGE_ZONE - dist_x) / EDGE_ZONE);
        let t_y = smoothstep((EDGE_ZONE - dist_y) / EDGE_ZONE);
        let pan_x = dir_x * t_x * width * SPEED_FACTOR * dt;
        let pan_y = dir_y * t_y * height * SPEED_FACTOR * dt;
        if pan_x == 0. && pan_y == 0. {
            return true;
        }
        let Some(mut camera) = self.effective_camera() else {
            self.edge_scroll_active = false;
            return false;
        };
        camera.pan(pan_x, pan_y);
        self.set_camera(camera, cx);
        if self.crop_drag.is_some()
            && let Some(doc_size) = self
                .active_document
                .as_ref()
                .map(|document| document.canvas.dimensions())
        {
            let bounds = std::rc::Rc::clone(&self.canvas_bounds);
            self.update_crop_drag_at(
                position,
                self.pointer_modify,
                self.pointer_alt,
                &bounds,
                doc_size,
                cx,
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::mount_fixture_app;
    use crate::test_support::ScratchDirectory as TestDirectory;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, point, px};

    #[gpui_kit::test]
    fn leaving_edge_zone_clears_active_flag_so_reentry_restarts(cx: &mut gpui_kit::TestAppContext) {
        let directory = TestDirectory::new();
        let (window, content, _source) = mount_fixture_app(cx, &directory);
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.select_canvas_tool(ToolId::Selection, cx);
            });
            window.render_frame(cx);
            let bounds = content.read(cx).canvas_bounds.get().expect("canvas bounds");
            let edge = point(bounds.origin.x + px(4.0), bounds.center().y);
            let center = bounds.center();
            content.update(cx, |app, cx| {
                app.pending_gesture = Some(crate::input_policy::PendingGesture {
                    tool: ToolId::Selection,
                    start: (0.0, 0.0),
                    last: (1.0, 1.0),
                    start_screen: (0.0, 0.0),
                    last_screen: (1.0, 1.0),
                    crop_start: None,
                    crop_pasteboard: false,
                    crop_replacement_started: false,
                    crop_modern_create: false,
                    crop_modern_drag_started: false,
                    crop_modern_preview: None,
                    crop_snap_targets: None,
                    shift: false,
                    alt: false,
                });
                app.track_edge_scroll(edge, cx);
                assert!(
                    app.edge_scroll_active_for_test(),
                    "edge entry activates scroll"
                );
                app.track_edge_scroll(center, cx);
                assert!(
                    !app.edge_scroll_step_for_test(0.016, cx),
                    "center position stops scroll"
                );
                assert!(
                    !app.edge_scroll_active_for_test(),
                    "stopping must clear edge_scroll_active"
                );
                app.track_edge_scroll(edge, cx);
                assert!(
                    app.edge_scroll_active_for_test(),
                    "re-entering the edge zone during the same drag restarts scroll"
                );
                app.stop_edge_scroll();
            });
        })
        .expect("test window remains open");
    }
}
