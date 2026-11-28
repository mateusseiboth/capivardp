// SPDX-License-Identifier: GPL-3.0-or-later
//! Widget that shows the remote frame buffer.
//!
//! When the remote desktop has the same size as the widget (in device
//! pixels, give or take the 1–2 px FreeRDP needs for an even width) the
//! texture is drawn 1:1 with nearest filtering, aligned to the pixel grid:
//! no resampling, so text stays sharp. Otherwise it is scaled to fit.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct RdpView {
        pub texture: RefCell<Option<gdk::Texture>>,
        /// Last drawn rectangle in widget coordinates: x, y, w, h.
        pub rect: Cell<(f64, f64, f64, f64)>,
        pub on_resize: RefCell<Option<Box<dyn Fn(i32, i32)>>>,
        /// Show the remote desktop at its real size (inside a ScrolledWindow).
        pub native: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RdpView {
        const NAME: &'static str = "CapRdpView";
        type Type = super::RdpView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for RdpView {}

    impl WidgetImpl for RdpView {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if self.native.get() {
                if let Some(tex) = self.texture.borrow().as_ref() {
                    let scale = self.obj().device_scale();
                    let px = if orientation == gtk::Orientation::Horizontal { tex.width() } else { tex.height() };
                    let size = (px as f64 / scale).ceil() as i32;
                    return (size, size, -1, -1);
                }
            }
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if let Some(cb) = self.on_resize.borrow().as_ref() {
                cb(width, height);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let Some(tex) = self.texture.borrow().clone() else { return };
            let (ww, wh) = (widget.width() as f64, widget.height() as f64);
            if ww <= 0.0 || wh <= 0.0 {
                return;
            }
            let scale = widget.device_scale();
            let (tw, th) = (tex.width() as f64 / scale, tex.height() as f64 / scale);

            let one_to_one = self.native.get() || ((tw - ww).abs() <= 2.5 && (th - wh).abs() <= 2.5);
            let (x, y, w, h, filter) = if one_to_one {
                // Native size: centered when smaller, top-left otherwise.
                let x = if tw < ww { ((ww - tw) / 2.0).floor() } else { 0.0 };
                let y = if th < wh { ((wh - th) / 2.0).floor() } else { 0.0 };
                (x, y, tw, th, gsk::ScalingFilter::Nearest)
            } else {
                let f = (ww / tw).min(wh / th);
                let (dw, dh) = (tw * f, th * f);
                let x = ((ww - dw) / 2.0).round();
                let y = ((wh - dh) / 2.0).round();
                let filter = if f < 1.0 { gsk::ScalingFilter::Trilinear } else { gsk::ScalingFilter::Linear };
                (x, y, dw, dh, filter)
            };
            self.rect.set((x, y, w, h));

            // Snap the origin to the device pixel grid (fractional scaling).
            let (ox, oy) = widget
                .compute_point(&widget.root().map(|r| r.upcast::<gtk::Widget>()).unwrap_or_else(|| widget.clone().upcast()), &graphene::Point::new(0.0, 0.0))
                .map(|p| (p.x() as f64, p.y() as f64))
                .unwrap_or((0.0, 0.0));
            let fx = (ox * scale).fract() / scale;
            let fy = (oy * scale).fract() / scale;

            snapshot.save();
            snapshot.translate(&graphene::Point::new(-fx as f32, -fy as f32));
            snapshot.append_scaled_texture(
                &tex,
                filter,
                &graphene::Rect::new(x as f32, y as f32, w as f32, h as f32),
            );
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct RdpView(ObjectSubclass<imp::RdpView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for RdpView {
    fn default() -> Self {
        Self::new()
    }
}

impl RdpView {
    pub fn new() -> Self {
        let v: Self = glib::Object::builder()
            .property("focusable", true)
            .property("can-focus", true)
            .property("hexpand", true)
            .property("vexpand", true)
            .build();
        v.set_overflow(gtk::Overflow::Hidden);
        v
    }

    /// Device pixels per logical pixel (fractional on scaled outputs).
    pub fn device_scale(&self) -> f64 {
        self.native()
            .and_then(|n| n.surface())
            .map(|s| s.scale())
            .unwrap_or_else(|| self.scale_factor() as f64)
            .max(1.0)
    }

    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    pub fn set_texture(&self, tex: Option<gdk::Texture>) {
        let size_changed = {
            let old = self.imp().texture.borrow();
            match (old.as_ref(), tex.as_ref()) {
                (Some(a), Some(b)) => a.width() != b.width() || a.height() != b.height(),
                (None, None) => false,
                _ => true,
            }
        };
        *self.imp().texture.borrow_mut() = tex;
        if size_changed && self.imp().native.get() {
            self.queue_resize();
        }
        self.queue_draw();
    }

    pub fn is_native(&self) -> bool {
        self.imp().native.get()
    }

    pub fn set_native(&self, native: bool) {
        self.imp().native.set(native);
        self.queue_resize();
        self.queue_draw();
    }

    /// Whether the remote frame matches the widget size (no scaling).
    pub fn fits(&self) -> bool {
        let Some(tex) = self.texture() else { return true };
        let scale = self.device_scale();
        let (tw, th) = (tex.width() as f64 / scale, tex.height() as f64 / scale);
        (tw - self.width() as f64).abs() <= 3.0 && (th - self.height() as f64).abs() <= 3.0
    }

    pub fn connect_resized<F: Fn(i32, i32) + 'static>(&self, f: F) {
        *self.imp().on_resize.borrow_mut() = Some(Box::new(f));
    }

    /// Widget coordinates -> remote desktop pixel coordinates.
    pub fn map_point(&self, x: f64, y: f64) -> (i32, i32) {
        let Some(tex) = self.texture() else { return (0, 0) };
        let (rx, ry, rw, rh) = self.imp().rect.get();
        if rw <= 0.0 || rh <= 0.0 {
            return (0, 0);
        }
        let (tw, th) = (tex.width() as f64, tex.height() as f64);
        let px = ((x - rx) / rw * tw).clamp(0.0, tw - 1.0);
        let py = ((y - ry) / rh * th).clamp(0.0, th - 1.0);
        (px as i32, py as i32)
    }
}
