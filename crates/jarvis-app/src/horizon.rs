//! Glöd. All sizes share a clock and two adjacent textures per egui context.
//! Each pixel in the strip is an index into a 224-colour plasma ramp
//! or one of 32 cool shadow colours inside the photon ring.
use crate::{app::JarvisApp, motion, theme, voice::Phase};
use egui::{Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, vec2};
use std::sync::LazyLock;

const WIDTH: usize = 480;
const HEIGHT: usize = 384;
const COUNT: usize = 160;
const BREATH: f32 = 0.012;
const VOICE: f32 = 0.095;
static STRIP: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let img = image::load_from_memory(include_bytes!("../../../assets/glod.png"))
        .expect("bundled Glöd strip must decode").into_luma8();
    assert_eq!(img.dimensions(), (WIDTH as u32, (HEIGHT * COUNT) as u32));
    img.into_raw()
});

#[derive(Clone, Copy, PartialEq, Debug)]
enum Activity { Ready, Listen, Speak, Analyse, Recall, Think, Build, Test, Wait, Error }

impl Activity {
    fn from_tool(activity: &str) -> Self {
        let lower = activity.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
        if has(&["test", "verifier", "kontroll", "check"]) { Self::Test }
        else if has(&["bygg", "skriv", "ändra", "rediger", "patch", "implement", "build", "edit", "write"]) { Self::Build }
        else if has(&["minne", "memory", "söker", "search", "hämtar"]) { Self::Recall }
        else if has(&["analy", "läs", "read", "inspekt", "gransk", "undersök"]) { Self::Analyse }
        else { Self::Think }
    }

    fn current(app: &mut JarvisApp) -> Self {
        match app.services.voice.phase {
            Phase::Listening(_) => return Self::Listen,
            Phase::Transcribing => return Self::Analyse,
            Phase::Idle => {}
        }
        if app.services.voice.speaker_active() { return Self::Speak; }
        if app.snap.pending_total() > 0 { return Self::Wait; }
        let teams = &app.snap.teams;
        let active = app.snap.chats().filter(|t| t.launched)
            .flat_map(|t| t.runtime.values().map(move |r| (t, r)))
            .filter(|(_,r)| r.status.is_busy())
            .max_by_key(|(t,r)| (t.id() == jarvis_core::assistant::ID, r.updated_at));
        if let Some((_,r)) = active { return Self::from_tool(&r.activity); }
        if teams.iter().any(|t| t.quick_answering) { return Self::Think; }
        if app.snap.chats().any(|t| t.launched && t.count(jarvis_core::model::RunStatus::Error) > 0) { return Self::Error; }
        Self::Ready
    }

    fn appearance(self) -> (&'static str, Color32, f32) {
        let rgb = Color32::from_rgb;
        match self {
            Self::Ready => ("Redo", rgb(255,123,46), 1.0),
            Self::Listen => ("Lyssnar", rgb(54,225,222), 1.15),
            Self::Speak => ("Talar", rgb(255,138,169), 1.35),
            Self::Analyse => ("Analyserar", rgb(99,171,255), 1.38),
            Self::Recall => ("Söker", rgb(185,136,255), 1.25),
            Self::Think => ("Tänker", rgb(148,130,255), 1.48),
            Self::Build => ("Arbetar", rgb(255,88,37), 1.6),
            Self::Test => ("Kontrollerar", rgb(53,233,148), 1.12),
            Self::Wait => ("Väntar på dig", rgb(255,156,42), 0.62),
            Self::Error => ("Fel", rgb(255,44,55), 0.52),
        }
    }
}

/// Use the same activity vocabulary on both paired clients.
pub fn team_phase(team: &crate::state::TeamView, quick: bool) -> Option<&'static str> {
    if quick { return Some(Activity::Think.appearance().0); }
    if !team.launched { return None; }
    team.runtime.values().filter(|r| r.status.is_busy()).max_by_key(|r| r.updated_at)
        .map(|r| Activity::from_tool(&r.activity).appearance().0)
}

fn palette(tint: Color32) -> [Color32; 256] {
    let base = Activity::Ready.appearance().1;
    std::array::from_fn(|i| {
        if i >= 224 {
            let b = ((i - 224) * 4) as u8;
            return Color32::from_rgb((0.71*b as f32) as u8, (0.88*b as f32) as u8, b);
        }
        let e = (i as f32 / 107.0).powi(2);
        let light = |k: f32, channel: u8, initial: u8| {
            let value = 255.0 * (1.0 - (-e*k).exp());
            let shift = channel as f32 - initial as f32;
            (value + shift*(1.0 - (-e*2.7).exp())/(1.0+e*0.49)).clamp(0.0,255.0) as u8
        };
        let r = light(2.67,tint.r(),base.r());
        let g = light(0.852,tint.g(),base.g());
        let b = light(0.34,tint.b(),base.b());
        Color32::from_rgb(r,g,b)
    })
}

fn frame(index: usize, tint: Color32, small: bool) -> ColorImage {
    let lut = palette(tint);
    let stride = if small { 4 } else { 1 };
    let start = index * WIDTH * HEIGHT;
    let src = &STRIP[start..start + WIDTH * HEIGHT];
    // Disk light crosses the pupil, and cool pixels also occur in the outer mist.
    // Opacity therefore depends on radius as well as the palette index.
    let glow = lut.map(|c| Color32::from_rgba_premultiplied(
        c.r(), c.g(), c.b(), c.r().max(c.g()).max(c.b())
    ));
    // Most pixels are just a palette lookup. Only visit the narrow transition
    // annulus individually, using cached offsets for both source resolutions.
    struct Mask {
        pupil: Vec<(usize,usize)>,
        edge: Vec<(usize,u8)>,
    }
    static MASKS: [std::sync::OnceLock<Mask>; 2] = [const { std::sync::OnceLock::new() }; 2];
    let mask = MASKS[usize::from(small)].get_or_init(|| {
        let mut mask = Mask { pupil: Vec::new(), edge: Vec::new() };
        for y in (0..HEIGHT).step_by(stride) {
            for x in (0..WIDTH).step_by(stride) {
                let radius = (x as f32 - WIDTH as f32/2.).hypot(y as f32 - HEIGHT as f32/2.);
                let src = y*WIDTH+x;
                let dst = (y/stride)*(WIDTH/stride)+x/stride;
                if radius <= 84. { mask.pupil.push((src,dst)); }
                else if radius < 96. { mask.edge.push((dst,((96.-radius)*21.25) as u8)); }
            }
        }
        mask
    });
    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT / (stride * stride));
    if small {
        for row in src.chunks_exact(WIDTH).step_by(stride) {
            for &i in row.iter().step_by(stride) {
                pixels.push(glow[i as usize]);
            }
        }
    } else {
        for &i in src {
            pixels.push(glow[i as usize]);
        }
    }
    for &(pos,dst) in &mask.pupil { pixels[dst] = lut[src[pos] as usize]; }
    for &(dst,opacity) in &mask.edge {
        let c = pixels[dst];
        pixels[dst] = Color32::from_rgba_premultiplied(c.r(),c.g(),c.b(),c.a().max(opacity));
    }
    ColorImage::new([WIDTH/stride,HEIGHT/stride], pixels)
}

/// Each interpolated layer must cover the same amount of the background.
/// Otherwise a bright cloud that moves away leaves its old opacity behind.
/// Add back the extra bit of page hidden by the shared coverage. This also
/// keeps pixels transparent where both source frames are clear.
fn samples(index: usize, tint: Color32, small: bool, paper: Color32, reduced: bool) -> (ColorImage, Option<ColorImage>) {
    let mut first = frame(index, tint, small);
    if reduced {
        return (first, None);
    }
    let mut second = frame((index + 1) % COUNT, tint, small);
    let backdrop: [Color32; 256] = std::array::from_fn(|i| {
        let scale = |c: u8| ((usize::from(c) * i + 127) / 255) as u8;
        Color32::from_rgb(scale(paper.r()), scale(paper.g()), scale(paper.b()))
    });
    for (a, b) in first.pixels_mut().iter_mut().zip(second.pixels_mut()) {
        let (fainter, coverage) = match a.a().cmp(&b.a()) {
            std::cmp::Ordering::Less => (a, b.a()),
            std::cmp::Ordering::Greater => (b, a.a()),
            std::cmp::Ordering::Equal => continue,
        };
        let add = backdrop[usize::from(coverage - fainter.a())];
        *fainter = Color32::from_rgba_premultiplied(
            fainter.r() + add.r(), fainter.g() + add.g(), fainter.b() + add.b(), coverage,
        );
    }
    (first, Some(second))
}

// Keep fractional channel values between display ticks. Feeding truncated
// 8-bit values back into the fade stalls rising channels at high refresh rates.
#[derive(Clone, Copy)]
struct Tint([f32; 3]);

impl Tint {
    fn new(color: Color32) -> Self {
        Self([color.r(), color.g(), color.b()].map(f32::from))
    }

    fn advance(&mut self, target: Color32, dt: f64, reduced: bool) -> Color32 {
        let goal = Self::new(target);
        if reduced || self.0.into_iter().zip(goal.0).all(|(a, b)| (a - b).abs() < 7.0) {
            *self = goal;
            return target;
        }
        let gain = 1.0 - (-10.0 * dt as f32).exp();
        for (value, channel) in self.0.iter_mut().zip(goal.0) {
            *value += (channel - *value) * gain;
        }
        let [r, g, b] = self.0.map(|v| v.round() as u8);
        Color32::from_rgb(r, g, b)
    }
}

#[derive(Clone)]
struct Animation {
    handle: TextureHandle,
    next: Option<TextureHandle>,
    paper: Color32,
    index: usize,
    transition: Tint,
    tint: Color32,
    time: f64,
    phase: f64,
    scale: f32,
}

impl Animation {
    fn new(ctx: &Context, now: f64, target: Color32, small: bool, paper: Color32, reduced: bool) -> Self {
        let (first, next) = samples(0, target, small, paper, reduced);
        Animation {
            handle: ctx.load_texture("Glöd", first, TextureOptions::LINEAR),
            next: next.map(|image| ctx.load_texture("Glöd +1", image, TextureOptions::LINEAR)),
            paper,
            transition: Tint::new(target),
            time: now, phase: 0.0, index: 0, tint: target, scale: 1.0,
        }
    }

    fn refresh(&mut self, ctx: &Context, index: usize, tint: Color32, small: bool, paper: Color32, reduced: bool) {
        let refresh = tint != self.tint || small != (self.handle.resolution()[0] < WIDTH)
            || self.paper != paper || self.next.is_none() != reduced;
        if index != self.index || refresh {
            let (first, next) = samples(index, tint, small, paper, reduced);
            self.handle.set(first, TextureOptions::LINEAR);
            match (self.next.as_mut(), next) {
                (Some(texture), Some(image)) => texture.set(image, TextureOptions::LINEAR),
                (None, Some(image)) => self.next = Some(ctx.load_texture("Glöd +1", image, TextureOptions::LINEAR)),
                (_, None) => self.next = None,
            }
            self.index = index;
            self.tint = tint;
            self.paper = paper;
        }
    }
}

fn key() -> Id { Id::unique("anton-glod") }

pub fn update(app: &mut JarvisApp, ctx: &Context) -> &'static str {
    let activity = Activity::current(app);
    let (label,target,speed) = activity.appearance();
    let small = app.welcome.is_none();
    let reduced = motion::reduced();
    let paper = theme::pal().page;
    let now = ctx.input(|i| i.time);
    let mut anim = ctx.data(|d| d.get_temp::<Animation>(key()))
        .unwrap_or_else(|| Animation::new(ctx, now, target, small, paper, reduced));
    let dt = (now - anim.time).clamp(0.0,0.12);
    anim.time = now;
    anim.phase = if reduced { 0.0 } else { advance(anim.phase, speed, dt) };
    let index = anim.phase as usize;
    let tint = anim.transition.advance(target, dt, reduced);
    anim.refresh(ctx, index, tint, small, paper, reduced);
    anim.scale = if reduced {
        1.0
    } else {
        let level = match activity {
            Activity::Listen => *app.services.voice.level.lock().unwrap(),
            Activity::Speak => 0.35 + 0.22*(now*14.0).sin() as f32,
            _ => 0.0,
        };
        1.0 + BREATH * (now * 1.1).sin() as f32 + VOICE * level
    };
    ctx.data_mut(|d| d.insert_temp(key(),anim));
    label
}

fn advance(phase: f64, speed: f32, seconds: f64) -> f64 {
    // Keep the original 24 source frames per second regardless of display rate.
    (phase + 24.0 * f64::from(speed) * seconds) % COUNT as f64
}

pub fn paint(p: &Painter, center: Pos2, width: f32) {
    // Long threads lay out off-screen messages too. Test the maximum pulse
    // before acquiring texture handles or transforming any mesh vertices.
    let max_size = vec2(width, width * 0.8) * (1.0 + BREATH + VOICE);
    if !p.clip_rect().intersects(Rect::from_center_size(center, max_size)) {
        return;
    }
    let Some(anim) = p.ctx().data(|d| d.get_temp::<Animation>(key())) else { return };
    let w = width*anim.scale;
    let rect = Rect::from_center_size(center,vec2(w,w*0.8));
    // Feather the outer glow into the actual surface, including daylight mode.
    static GRIDS: [std::sync::OnceLock<egui::Mesh>; 4] = [const { std::sync::OnceLock::new() }; 4];
    let dark = theme::is_dark();
    let large = width > 200.;
    let grid = &GRIDS[2 * usize::from(dark) + usize::from(large)];
    let grid = grid.get_or_init(|| fade_grid(if large { 30 } else { 16 }, dark));
    let weight = anim.phase.fract();
    // Apply the fade mask once. The second layer contributes only additive
    // light, so blending never darkens the centre or doubles the halo.
    let first = (anim.handle.id(), false);
    let next = anim.next.as_ref().filter(|_| weight > 0.0).map(|t| (t.id(), true));
    for (texture, additive) in std::iter::once(first).chain(next) {
        let mut mesh = grid.clone();
        mesh.texture_id = texture;
        for vertex in &mut mesh.vertices {
            vertex.pos = rect.min + rect.size() * vertex.uv.to_vec2();
            let mask = vertex.color.a();
            let next = (f64::from(mask) * weight).round() as u8;
            let (light, alpha) = if additive { (next, 0) } else { (mask - next, mask) };
            vertex.color = Color32::from_rgba_premultiplied(light, light, light, alpha);
        }
        p.add(mesh);
    }
}

fn fade_grid(steps: u32, dark: bool) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    for y in 0..=steps {
        for x in 0..=steps {
            let uv = egui::pos2(x as f32/steps as f32,y as f32/steps as f32);
            let d = uv - egui::pos2(0.5,0.5);
            // The outermost vertices must be transparent on all four sides.
            let distance = d.x.hypot(d.y*1.04);
            let a = if dark {
                ((0.49-distance)*5.8).clamp(0.,1.)
            } else {
                ((0.447-distance)*4.3).clamp(0.,1.)
            };
            mesh.vertices.push(egui::epaint::Vertex {
                pos: uv, uv,
                color: Color32::from_white_alpha((255.0*a*a*(3.0-2.0*a)) as u8),
            });
            if x>0 && y>0 {
                let k = y*(steps+1)+x;
                mesh.add_triangle(k-steps-2,k-steps-1,k);
                mesh.add_triangle(k-steps-2,k,k-1);
            }
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glod_motion_preserves_speed_and_wraps_at_every_refresh_rate() {
        for speed in [0.52,0.62,1.0,1.15,1.35,1.38,1.6] {
            for hz in [60,120,240] {
                let mut phase = 159.5;
                for _ in 0..hz {
                    phase = advance(phase,speed,1.0/f64::from(hz));
                }
                assert!((phase - (24.0*f64::from(speed)-0.5)).abs() < 1e-8);
            }
        }
    }
    #[test]
    fn cached_glow_matches_radial_opacity_pixel_for_pixel() {
        let tint = Activity::Ready.appearance().1;
        let lut = palette(tint);
        for small in [true,false] {
            let stride = if small { 4 } else { 1 };
            for index in [0,COUNT-1] {
                let image = frame(index,tint,small);
                for (n,pixel) in image.pixels().iter().enumerate() {
                    let x = n % (WIDTH/stride) * stride;
                    let y = n / (WIDTH/stride) * stride;
                    let c = lut[STRIP[index*WIDTH*HEIGHT+y*WIDTH+x] as usize];
                    let radius = (x as f32 - 240.).hypot(y as f32 - 192.);
                    let core = ((96.-radius)*21.25).clamp(0.,255.) as u8;
                    let alpha = core.max(c.r()).max(c.g()).max(c.b());
                    assert_eq!(*pixel,Color32::from_rgba_premultiplied(c.r(),c.g(),c.b(),alpha));
                }
            }
        }
    }

    #[test]
    fn glod_has_clear_surround_and_dark_opaque_center() {
        for small in [false,true] {
            let image = frame(0,Activity::Ready.appearance().1,small);
            let w = if small { WIDTH/4 } else { WIDTH };
            let h = if small { HEIGHT/4 } else { HEIGHT };
            let pixels=image.pixels();
            assert_eq!(pixels[0].a(),0);
            assert!(pixels[h/2*w+w/2].a()>245);
            let surround = pixels[w*(h/5)+w/2];
            println!("halo pixel {surround:?}");
            assert!(surround.a()<250);
        }
    }

    #[test]
    fn glod_crossfade_matches_both_frames_over_the_page() {
        // With the first layer providing alpha for both, every interpolated
        // pixel must equal the same mix of the two independently drawn frames.
        // This endpoint test also covers bilinear samples between source pixels.
        for (small, index, state) in [
            (false, 0, Activity::Ready),
            (true, COUNT - 1, Activity::Build),
            (true, 23, Activity::Analyse),
        ] {
            let tint = state.appearance().1;
            let a = frame(index, tint, small);
            let b = frame((index + 1) % COUNT, tint, small);
            for paper in [theme::LIGHT.page, theme::DARK.page] {
                let (left, right) = samples(index, tint, small, paper, false);
                let right = right.expect("animation requires two source frames");
                for (p, (&first, &second)) in a.pixels().iter().zip(b.pixels()).enumerate() {
                    let coverage = first.a().max(second.a());
                    for (raw, image) in [(first, &left), (second, &right)] {
                        let encoded = image.pixels()[p];
                        assert_eq!(encoded.a(), coverage, "pixel {p} has stale alpha");
                        for (src, dst, bg) in [
                            (raw.r(), encoded.r(), paper.r()),
                            (raw.g(), encoded.g(), paper.g()),
                            (raw.b(), encoded.b(), paper.b()),
                        ] {
                            let original = u16::from(src) * 255 + u16::from(255 - raw.a()) * u16::from(bg);
                            let blended = u16::from(dst) * 255 + u16::from(255 - coverage) * u16::from(bg);
                            assert!(original.abs_diff(blended) <= 127, "channel drift at pixel {p}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn glod_reduced_motion_only_prepares_the_still_image() {
        let tint = Activity::Listen.appearance().1;
        let (still, next) = samples(0, tint, true, theme::LIGHT.page, true);
        assert!(next.is_none(), "a static logo needs no second texture");
        assert_eq!(still.pixels(), frame(0, tint, true).pixels());
    }

    #[test]
    fn glod_activity_reaches_the_requested_tint_at_every_refresh_rate() {
        let idle = Activity::Ready.appearance().1;
        for activity in [
            Activity::Listen, Activity::Speak, Activity::Analyse, Activity::Recall,
            Activity::Think, Activity::Build, Activity::Test, Activity::Wait, Activity::Error,
        ] {
            let target = activity.appearance().1;
            for hz in [60, 120, 144] {
                let mut tint = Tint::new(idle);
                let mut color = idle;
                for _ in 0..hz {
                    color = tint.advance(target, 1.0 / f64::from(hz), false);
                }
                assert_eq!(color, target, "{activity:?} stalled at {hz} Hz");
                assert_eq!(tint.advance(idle, 0.0, true), idle, "reduced motion is immediate");
            }
        }
    }

    #[test]
    fn glod_only_builds_meshes_for_visible_chat_rows() {
        let ctx = Context::default();
        let mut fixture = None;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            // Retain the fixture until after egui has submitted the shapes.
            let texture = ui.ctx().load_texture(
                "test avatar", ColorImage::new([1, 1], vec![Color32::WHITE]), TextureOptions::LINEAR,
            );
            fixture = Some(texture.clone());
            let animation = Animation {
                handle: texture, next: None, paper: theme::LIGHT.page, index: 0,
                transition: Tint::new(Color32::WHITE), tint: Color32::WHITE,
                time: 0.0, phase: 0.0, scale: 1.0,
            };
            ui.ctx().data_mut(|d| d.insert_temp(key(), animation));
            let clip = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(60.0, 60.0));
            let painter = ui.painter().with_clip_rect(clip);
            // The first avatar overlaps the bottom edge. The others are off screen.
            for row in 0..100 {
                paint(&painter, egui::pos2(30.0, 72.0 + row as f32 * 60.0), 60.0);
            }
            ui.ctx().data_mut(|d| d.remove::<Animation>(key()));
        });
        // This headless check inspects meshes without consuming GPU commands.
        // Discard the deltas before any assertion, including on failure.
        out.textures_delta.clear();
        let id = fixture.as_ref().expect("fixture must be drawn").id();
        let count = out.shapes.iter().filter(|s| {
            matches!(&s.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == id)
        }).count();
        assert_eq!(count, 1, "off-screen avatars should not produce meshes");
    }

    // Replay the actual texture deltas. A byte count alone cannot detect
    // stale pixels left on screen by a partial update.
    #[derive(Default)]
    struct Display {
        images: std::collections::HashMap<egui::TextureId, ColorImage>,
    }

    impl Display {
        fn capture(&mut self, ctx: &Context, anim: &Animation) -> (usize, usize) {
            let mut deltas = ctx.tex_manager().write().take_delta();
            let updates = std::mem::take(&mut deltas.set);
            for &id in &deltas.free {
                self.images.remove(&id);
            }
            deltas.clear();
            let mut count = 0;
            let mut bytes = 0;
            for (id, changes) in updates {
                if id != anim.handle.id() && Some(id) != anim.next.as_ref().map(TextureHandle::id) {
                    continue;
                }
                for change in changes {
                    let egui::ImageData::Color(image) = change.image;
                    count += 1;
                    bytes += image.pixels().len() * 4;
                    if let Some([x, y]) = change.pos {
                        let dest = self.images.get_mut(&id).expect("first upload must be complete");
                        let width = dest.width();
                        for (row, pixels) in image.pixels().chunks_exact(image.width()).enumerate() {
                            let start = (y + row) * width + x;
                            dest.pixels_mut()[start..start + pixels.len()].copy_from_slice(pixels);
                        }
                    } else {
                        self.images.insert(id, (*image).clone());
                    }
                }
            }
            (count, bytes)
        }

        fn assert_pixels(&self, anim: &Animation, small: bool, reduced: bool) {
            let (first, next) = samples(anim.index, anim.tint, small, anim.paper, reduced);
            assert!(self.images[&anim.handle.id()] == first, "first frame {} differs", anim.index);
            assert_eq!(anim.next.is_none(), reduced);
            if let Some(second) = next {
                let id = anim.next.as_ref().unwrap().id();
                assert!(self.images[&id] == second, "next frame after {} differs", anim.index);
            }
        }
    }

    #[test]
    fn glod_texture_updates_preserve_pixels_across_wrap_and_speed_changes() {
        let ctx = Context::default();
        let mut display = Display::default();
        let idle = Activity::Ready.appearance().1;
        let mut anim = Animation::new(&ctx, 0.0, idle, false, theme::DARK.page, false);
        assert_eq!(display.capture(&ctx, &anim), (2, WIDTH * HEIGHT * 8));
        display.assert_pixels(&anim, false, false);
        for (phase, dt, activity, small, reduced, dark, expected) in [
            (0.0, 1.0 / 120.0, Activity::Ready, false, false, true, 0),
            (0.9, 1.0 / 120.0, Activity::Ready, false, false, true, 1),
            (1.8, 1.0 / 120.0, Activity::Build, false, false, false, 2),
            (157.0, 0.06, Activity::Build, false, false, false, COUNT - 1),
            (159.9, 1.0 / 120.0, Activity::Build, false, false, false, 0),
            (0.0, 0.0, Activity::Listen, false, true, false, 0),
            (0.0, 0.0, Activity::Listen, false, false, false, 0),
            (0.0, 0.0, Activity::Listen, true, false, false, 0),
            (0.9, 1.0 / 120.0, Activity::Wait, true, false, true, 1),
            (0.0, 0.0, Activity::Test, true, true, false, 0),
            (0.0, 0.0, Activity::Test, false, true, false, 0),
        ] {
            let (_, tint, speed) = activity.appearance();
            let index = advance(phase, speed, dt) as usize;
            assert_eq!(index, expected);
            let page = if dark { theme::DARK.page } else { theme::LIGHT.page };
            anim.refresh(&ctx, index, tint, small, page, reduced);
            let (calls, _) = display.capture(&ctx, &anim);
            assert!(calls <= 2);
            assert_eq!(anim.index, index);
            display.assert_pixels(&anim, small, reduced);
        }
    }

    #[test]
    fn glod_texture_updates_skip_unchanged_pixels() {
        let ctx = Context::default();
        let mut display = Display::default();
        for small in [false, true] {
            let tint = Activity::Ready.appearance().1;
            let paper = theme::DARK.page;
            let mut anim = Animation::new(&ctx, 0.0, tint, small, paper, false);
            let (_, full) = display.capture(&ctx, &anim);
            let mut uploaded = 0;
            for index in 1..=24 {
                anim.refresh(&ctx, index, tint, small, paper, false);
                let (calls, bytes) = display.capture(&ctx, &anim);
                assert_eq!(calls, 2);
                uploaded += bytes;
            }
            display.assert_pixels(&anim, small, false);
            eprintln!("small={small} uploaded {uploaded} of {} bytes", full * 24);
            assert!(uploaded < full * 24, "unchanged outer pixels were uploaded again");
        }
    }

    #[test]
    fn glod_motion_and_activity_colours() {
        let idle = Activity::Ready.appearance().1;
        let first = frame(0,idle,false);
        let next = frame(1,idle,false);
        let blue = frame(0,Activity::Analyse.appearance().1,false);
        assert!(first.pixels().iter().zip(next.pixels()).filter(|(a,b)| *a != *b).count() > 10000);
        assert!(first.pixels().iter().zip(blue.pixels()).any(|(a,b)| a.r()>170 && b.b()>b.r()));
        assert_eq!(Activity::from_tool("Läser fil"), Activity::Analyse);
        assert_eq!(Activity::from_tool("Skriver kod"), Activity::Build);
        assert_eq!(Activity::from_tool("Kör tester"), Activity::Test);
    }
}
