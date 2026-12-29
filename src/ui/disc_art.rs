use crate::disc::DiscKind;
use crate::visualizer::{SpectrumSnapshot, NUM_BANDS};
use gtk4::cairo::{Context, Format, ImageSurface, LinearGradient, RadialGradient};
use gtk4::prelude::*;
use gtk4::DrawingArea;
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscVisualTheme {
    Idle,
    AudioCd,
    Dvd,
    DvdAudio,
    BluRay,
    LocalAudio,
    LocalVideo,
}

impl DiscVisualTheme {
    pub fn from_disc_kind(kind: DiscKind) -> Self {
        match kind {
            DiscKind::Empty => DiscVisualTheme::Idle,
            DiscKind::AudioCd => DiscVisualTheme::AudioCd,
            DiscKind::DvdVideo => DiscVisualTheme::Dvd,
            DiscKind::DvdAudio => DiscVisualTheme::DvdAudio,
            DiscKind::BluRay => DiscVisualTheme::BluRay,
            DiscKind::DataDisc => DiscVisualTheme::LocalVideo,
        }
    }

    fn palette(self) -> ((f64, f64, f64), (f64, f64, f64), (f64, f64, f64), &'static str) {
        match self {
            DiscVisualTheme::Idle => ((0.20, 0.72, 0.98), (0.58, 0.42, 0.98), (0.36, 0.94, 1.00), "SPINDECK"),
            DiscVisualTheme::AudioCd => ((0.82, 0.88, 0.98), (0.20, 0.86, 1.00), (0.86, 0.48, 1.00), "CD-DA"),
            DiscVisualTheme::Dvd => ((0.96, 0.74, 0.30), (0.98, 0.50, 0.24), (1.00, 0.90, 0.62), "DVD"),
            DiscVisualTheme::DvdAudio => ((0.96, 0.66, 0.28), (0.30, 0.88, 0.84), (1.00, 0.88, 0.54), "DVD-A"),
            DiscVisualTheme::BluRay => ((0.18, 0.78, 1.00), (0.38, 0.54, 1.00), (0.72, 0.44, 1.00), "BLU-RAY"),
            DiscVisualTheme::LocalAudio => ((0.66, 0.42, 1.00), (0.22, 0.88, 1.00), (0.96, 0.44, 0.82), "AUDIO"),
            DiscVisualTheme::LocalVideo => ((0.18, 0.86, 0.80), (0.26, 0.66, 1.00), (0.58, 0.98, 0.90), "VIDEO"),
        }
    }
}

pub struct SpinningDisc {
    pub area: DrawingArea,
    spinning: Rc<Cell<bool>>,
    theme: Rc<Cell<DiscVisualTheme>>,
    spectrum: Rc<RefCell<SpectrumSnapshot>>,
    spectrum_source: Rc<RefCell<Option<Rc<crate::visualizer::AudioVisualizer>>>>,
}

struct DiscSpriteCache {
    size: i32,
    scale: i32,
    theme: DiscVisualTheme,
    surface: ImageSurface,
}

impl SpinningDisc {
    pub fn new(size: i32) -> Self {
        let area = DrawingArea::new();
        area.set_content_width(size);
        area.set_content_height(size);
        area.set_halign(gtk4::Align::Center);
        area.set_valign(gtk4::Align::Center);

        let angle = Rc::new(Cell::new(0.45));
        let spinning = Rc::new(Cell::new(false));
        let theme = Rc::new(Cell::new(DiscVisualTheme::Idle));
        let spectrum = Rc::new(RefCell::new(SpectrumSnapshot::default()));
        let spectrum_source: Rc<RefCell<Option<Rc<crate::visualizer::AudioVisualizer>>>> =
            Rc::new(RefCell::new(None));
        let sprite_cache: Rc<RefCell<Option<DiscSpriteCache>>> = Rc::new(RefCell::new(None));

        let a_draw = angle.clone();
        let t_draw = theme.clone();
        let sp_draw = spectrum.clone();
        let cache_draw = sprite_cache.clone();
        area.set_draw_func(move |w, cr, width, height| {
            draw_disc(
                cr,
                width as f64,
                height as f64,
                w.scale_factor().max(1),
                a_draw.get(),
                t_draw.get(),
                &sp_draw.borrow(),
                &mut cache_draw.borrow_mut(),
            );
        });

        let a_tick = angle.clone();
        let s_tick = spinning.clone();
        let sp_tick = spectrum.clone();
        let src_tick = spectrum_source.clone();
        let idle_frame = Cell::new(0u8);
        area.add_tick_callback(move |widget, _| {
            if !widget.is_mapped() {
                return gtk4::glib::ControlFlow::Continue;
            }
            if let Some(ref viz) = *src_tick.borrow() {
                *sp_tick.borrow_mut() = viz.snapshot();
            }
            if s_tick.get() {
                a_tick.set((a_tick.get() + 0.018) % (2.0 * PI));
                widget.queue_draw();
            } else {
                // Idle disc turns slowly; skip frames to cut CPU/GPU load on laptops
                let f = idle_frame.get().wrapping_add(1);
                idle_frame.set(f);
                if f % 4 == 0 {
                    a_tick.set((a_tick.get() + 0.0096) % (2.0 * PI));
                    widget.queue_draw();
                }
            }
            gtk4::glib::ControlFlow::Continue
        });

        Self {
            area,
            spinning,
            theme,
            spectrum,
            spectrum_source,
        }
    }

    /// Binds a live AudioVisualizer so spectrum data is pulled on every display frame
    /// (matched 1:1 with the disc's spinning animation refresh rate).
    pub fn set_visualizer(&self, viz: Rc<crate::visualizer::AudioVisualizer>) {
        *self.spectrum_source.borrow_mut() = Some(viz);
    }

    pub fn set_spectrum(&self, snap: SpectrumSnapshot) {
        *self.spectrum.borrow_mut() = snap;
        self.area.queue_draw();
    }

    pub fn set_size(&self, size: i32) {
        let size = size.max(64);
        self.area.set_content_width(size);
        self.area.set_content_height(size);
        self.area.queue_resize();
        self.area.queue_draw();
    }

    pub fn set_spinning(&self, spinning: bool) {
        self.spinning.set(spinning);
    }

    pub fn set_theme(&self, theme: DiscVisualTheme) {
        self.theme.set(theme);
        self.area.queue_draw();
    }
}

/// Creates a miniature Cairo artwork widget for console carousel & library cards.
pub fn make_card_artwork(theme: DiscVisualTheme, height: i32, seed: u64) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_height(height);
    area.set_hexpand(true);
    area.add_css_class("card-art-frame");
    area.set_draw_func(move |_w, cr, width, height| {
        draw_card_art(cr, width as f64, height as f64, theme, seed);
    });
    area
}

fn draw_card_art(cr: &Context, w: f64, h: f64, theme: DiscVisualTheme, seed: u64) {
    if w <= 4.0 || h <= 4.0 {
        return;
    }
    let (c1, c2, c3, _stamp) = theme.palette();
    let r_corner = 14.0_f64.min(w * 0.12).min(h * 0.15);

    // Rounded rectangle clip
    cr.new_sub_path();
    cr.arc(w - r_corner, r_corner, r_corner, -PI * 0.5, 0.0);
    cr.arc(w - r_corner, h - r_corner, r_corner, 0.0, PI * 0.5);
    cr.arc(r_corner, h - r_corner, r_corner, PI * 0.5, PI);
    cr.arc(r_corner, r_corner, r_corner, PI, PI * 1.5);
    cr.close_path();
    cr.clip();

    // Rich diagonal console gradient backdrop
    let phase = ((seed % 5) as f64) * 0.08;
    let bg = LinearGradient::new(0.0, 0.0, w, h);
    bg.add_color_stop_rgba(0.0, c2.0 * (0.28 + phase), c2.1 * 0.30, c2.2 * 0.42, 1.0);
    bg.add_color_stop_rgba(0.55, 0.07, 0.11, 0.24, 1.0);
    bg.add_color_stop_rgba(1.0, c1.0 * 0.36, c1.1 * 0.34, c1.2 * 0.46, 1.0);
    let _ = cr.set_source(&bg);
    let _ = cr.paint();

    // Atmospheric orb
    let orb = RadialGradient::new(
        w * (0.25 + ((seed % 3) as f64) * 0.25),
        h * 0.32,
        h * 0.05,
        w * 0.5,
        h * 0.5,
        w.max(h) * 0.72,
    );
    orb.add_color_stop_rgba(0.0, c3.0, c3.1, c3.2, 0.40);
    orb.add_color_stop_rgba(0.5, c1.0, c1.1, c1.2, 0.14);
    orb.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    let _ = cr.set_source(&orb);
    let _ = cr.paint();

    // Stylized mini optical disc silhouette peeking from center-right
    let dr = h * 0.42;
    let dx = w * 0.62;
    let dy = h * 0.50;
    let _ = cr.save();
    cr.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
    cr.new_sub_path();
    cr.arc(dx, dy, dr, 0.0, 2.0 * PI);
    cr.new_sub_path();
    cr.arc(dx, dy, dr * 0.18, 0.0, 2.0 * PI);
    cr.clip();

    let disc_g = LinearGradient::new(dx - dr, dy - dr, dx + dr, dy + dr);
    disc_g.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.52);
    disc_g.add_color_stop_rgba(0.32, c1.0, c1.1, c1.2, 0.44);
    disc_g.add_color_stop_rgba(0.62, c3.0, c3.1, c3.2, 0.48);
    disc_g.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.30);
    let _ = cr.set_source(&disc_g);
    let _ = cr.paint();
    let _ = cr.restore();

    // Crisp outer rim
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42);
    cr.set_line_width(1.2);
    cr.arc(dx, dy, dr, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    // Subtle bottom vignette for badge legibility
    let vig = LinearGradient::new(0.0, h * 0.55, 0.0, h);
    vig.add_color_stop_rgba(0.0, 0.02, 0.04, 0.10, 0.0);
    vig.add_color_stop_rgba(1.0, 0.02, 0.04, 0.10, 0.56);
    let _ = cr.set_source(&vig);
    let _ = cr.paint();
}

/// Pre-renders the expensive rotating disc body (rainbow diffraction wedges,
/// specular beams, 20+ concentric tracks, frosted hub, stamp text) once per
/// `(size, theme)` into an offscreen ARGB32 ImageSurface so animation frames
/// only do a single fast rotated blit + FFT spectrum bars.
fn build_disc_sprite(sprite_sz: i32, scale: i32, theme: DiscVisualTheme) -> Option<ImageSurface> {
    let px_sz = (sprite_sz.saturating_mul(scale)).max(32);
    let surface = ImageSurface::create(Format::ARgb32, px_sz, px_sz).ok()?;
    let cr = Context::new(&surface).ok()?;
    cr.scale(scale as f64, scale as f64);
    let cx = sprite_sz as f64 * 0.5;
    let cy = sprite_sz as f64 * 0.5;
    let r = sprite_sz as f64 * 0.48;
    let (c1, c2, c3, stamp) = theme.palette();

    let _ = cr.save();
    cr.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
    cr.new_sub_path();
    cr.arc(cx, cy, r, 0.0, 2.0 * PI);
    cr.new_sub_path();
    cr.arc(cx, cy, r * 0.14, 0.0, 2.0 * PI);
    cr.clip();

    // Brighter silver-iridescent optical disc base
    let base = RadialGradient::new(cx - r * 0.20, cy - r * 0.22, r * 0.08, cx, cy, r);
    base.add_color_stop_rgba(0.0, 0.86, 0.90, 0.96, 0.95);
    base.add_color_stop_rgba(0.28, 0.72, 0.78, 0.88, 0.95);
    base.add_color_stop_rgba(0.62, 0.82, 0.88, 0.96, 0.92);
    base.add_color_stop_rgba(0.90, 0.56, 0.66, 0.82, 0.95);
    base.add_color_stop_rgba(1.0, 0.90, 0.95, 1.0, 0.98);
    let _ = cr.set_source(&base);
    cr.paint().ok();

    let _ = cr.save();
    cr.translate(cx, cy);

    // Prism rainbow diffraction wedges
    for i in 0..2 {
        let _ = cr.save();
        cr.rotate(i as f64 * PI);
        let wedge = LinearGradient::new(-r * 0.08, 0.0, r, r * 0.34);
        wedge.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.0);
        wedge.add_color_stop_rgba(0.20, c1.0, c1.1, c1.2, 0.58);
        wedge.add_color_stop_rgba(0.42, c3.0, c3.1, c3.2, 0.46);
        wedge.add_color_stop_rgba(0.62, 1.0, 0.82, 0.44, 0.36);
        wedge.add_color_stop_rgba(0.80, c2.0, c2.1, c2.2, 0.38);
        wedge.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&wedge);
        cr.move_to(0.0, 0.0);
        cr.arc(0.0, 0.0, r, -0.52, 0.56);
        cr.close_path();
        let _ = cr.fill();
        let _ = cr.restore();
    }

    // Crisp specular white sheen beams
    for i in 0..2 {
        let _ = cr.save();
        cr.rotate(i as f64 * PI + 1.08);
        let sheen = LinearGradient::new(0.0, 0.0, r * 0.95, 0.0);
        sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.0);
        sheen.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.44);
        sheen.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&sheen);
        cr.move_to(0.0, 0.0);
        cr.arc(0.0, 0.0, r, -0.16, 0.18);
        cr.close_path();
        let _ = cr.fill();
        let _ = cr.restore();
    }

    // Fine concentric data tracks
    cr.set_line_width((r * 0.004).max(0.6));
    let mut gr = r * 0.37;
    let step = (r * 0.030).max(3.2);
    while gr < r * 0.96 {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
        cr.arc(0.0, 0.0, gr, 0.0, 2.0 * PI);
        let _ = cr.stroke();
        gr += step;
    }

    // Translucent frosted center clamping ring
    let hub = RadialGradient::new(0.0, 0.0, r * 0.14, 0.0, 0.0, r * 0.34);
    hub.add_color_stop_rgba(0.0, 0.12, 0.18, 0.32, 0.85);
    hub.add_color_stop_rgba(0.65, 0.56, 0.66, 0.82, 0.72);
    hub.add_color_stop_rgba(1.0, 0.92, 0.96, 1.0, 0.82);
    let _ = cr.set_source(&hub);
    cr.arc(0.0, 0.0, r * 0.34, 0.0, 2.0 * PI);
    let _ = cr.fill();

    // Rotating index arc & dot
    cr.set_source_rgba(c1.0, c1.1, c1.2, 0.92);
    cr.set_line_width((r * 0.016).max(1.6));
    cr.arc(0.0, 0.0, r * 0.275, -0.45, 0.45);
    let _ = cr.stroke();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
    cr.arc(r * 0.275, 0.0, (r * 0.020).max(2.0), 0.0, 2.0 * PI);
    let _ = cr.fill();

    // Subtle stamp text
    cr.select_font_face("Sans", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
    cr.set_font_size((r * 0.060).max(7.0));
    if let Ok(ext) = cr.text_extents(stamp) {
        cr.set_source_rgba(0.08, 0.14, 0.28, 0.78);
        cr.move_to(-ext.width() * 0.5, r * 0.235);
        let _ = cr.show_text(stamp);
    }

    let _ = cr.restore();

    // Crisp outer specular rim
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.76);
    cr.set_line_width((r * 0.014).max(1.2));
    cr.arc(cx, cy, r - 0.8, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    // Inner clear ring border
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.48);
    cr.set_line_width((r * 0.016).max(1.2));
    cr.arc(cx, cy, r * 0.21, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    let _ = cr.restore();

    // Inner spindle hole crisp edge
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.65);
    cr.set_line_width((r * 0.012).max(1.0));
    cr.arc(cx, cy, r * 0.14, 0.0, 2.0 * PI);
    let _ = cr.stroke();

    Some(surface)
}

fn draw_disc(
    cr: &Context,
    w: f64,
    h: f64,
    scale: i32,
    angle: f64,
    theme: DiscVisualTheme,
    spectrum: &SpectrumSnapshot,
    cache: &mut Option<DiscSpriteCache>,
) {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let r = w.min(h) * 0.36;
    if r <= 8.0 {
        return;
    }

    let (c1, c2, c3, _stamp) = theme.palette();
    let bass = spectrum.bass as f64;

    // Luminous Midnight Console atmospheric halo (reacts smoothly to real bass energy)
    let halo_r = r * (1.26 + bass * 0.22);
    let halo = RadialGradient::new(cx, cy, r * 0.48, cx, cy, halo_r);
    halo.add_color_stop_rgba(0.0, c1.0, c1.1, c1.2, (0.42 + bass * 0.34).min(0.85));
    halo.add_color_stop_rgba(0.45, c2.0, c2.1, c2.2, (0.20 + bass * 0.20).min(0.55));
    halo.add_color_stop_rgba(0.75, c3.0, c3.1, c3.2, 0.08 + bass * 0.08);
    halo.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    let _ = cr.set_source(&halo);
    cr.arc(cx, cy, halo_r, 0.0, 2.0 * PI);
    let _ = cr.fill();

    // Real FFT radial spectrum bars around the spinning disc
    let has_energy = spectrum.bands.iter().any(|&v| v > 0.01);
    if has_energy {
        let base_r = r * 1.07;
        let max_len = r * 0.30;
        cr.set_line_width((r * 0.026).max(2.6));
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        for i in 0..NUM_BANDS {
            let amp = spectrum.bands[i] as f64;
            if amp <= 0.01 {
                continue;
            }
            let theta = -PI * 0.5 + (i as f64 / NUM_BANDS as f64) * 2.0 * PI;
            let len = (amp * max_len).max(2.0);
            let x0 = cx + base_r * theta.cos();
            let y0 = cy + base_r * theta.sin();
            let x1 = cx + (base_r + len) * theta.cos();
            let y1 = cy + (base_r + len) * theta.sin();
            let mix = i as f64 / NUM_BANDS as f64;
            let cr_r = c1.0 * (1.0 - mix) + c3.0 * mix;
            let cr_g = c1.1 * (1.0 - mix) + c3.1 * mix;
            let cr_b = c1.2 * (1.0 - mix) + c3.2 * mix;
            cr.set_source_rgba(cr_r, cr_g, cr_b, 0.45 + amp * 0.52);
            cr.move_to(x0, y0);
            cr.line_to(x1, y1);
            let _ = cr.stroke();
        }
    }

    // Soft floating shadow
    let shadow = RadialGradient::new(cx, cy + r * 0.09, r * 0.55, cx, cy + r * 0.09, r * 1.05);
    shadow.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.48);
    shadow.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
    let _ = cr.set_source(&shadow);
    cr.arc(cx, cy + r * 0.09, r * 1.05, 0.0, 2.0 * PI);
    let _ = cr.fill();

    // Ensure cached disc sprite matches current logical diameter, HiDPI scale & theme
    let sprite_sz = ((r / 0.48).ceil() as i32).max(32);
    let needs_rebuild = match cache {
        Some(c) => c.size != sprite_sz || c.scale != scale || c.theme != theme,
        None => true,
    };
    if needs_rebuild {
        if let Some(surface) = build_disc_sprite(sprite_sz, scale, theme) {
            *cache = Some(DiscSpriteCache {
                size: sprite_sz,
                scale,
                theme,
                surface,
            });
        }
    }

    if let Some(ref c) = *cache {
        let inv = 1.0 / c.scale as f64;
        let half_px = (c.size * c.scale) as f64 * 0.5;
        let _ = cr.save();
        cr.translate(cx, cy);
        cr.rotate(angle);
        cr.scale(inv, inv);
        let _ = cr.set_source_surface(&c.surface, -half_px, -half_px);
        let _ = cr.paint();
        let _ = cr.restore();
    }
}
