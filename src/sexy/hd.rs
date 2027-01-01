//! HD screen (a port addition with no counterpart in the original).
//!
//! Off unless the player starts the game with `--hd`. When the game folder holds upscaled art (`hd\images\<name>.png`, exactly `K` times the
//! size of `images\<name>`, made from the player's own files by `tools/upscale_art.py`),
//! the frame's recorded blitter calls are also painted onto a screen `K` times larger:
//! images with HD art are copied from it pixel for pixel, the others are enlarged with
//! bilinear filtering. The 640x480 screen is still painted exactly as before and stays
//! what the game and the test hooks see; the HD screen only replaces what is displayed.
//!
//! HD art is not part of the launch read. It is loaded on worker threads when the game
//! loads the image it belongs to (a screen's or level's resources, before they are shown),
//! and dropped when the game frees that image. Until it is ready the image is drawn from
//! its original art. Art whose transparency does not match the image is not used.
//!
//! A file image the game draws into or cuts at runtime (`render_offscreen`, `CutOut`) drops
//! its HD art and is drawn from its pixels from then on.

use crate::sexy::blit::{additive_px, has_alpha, normal_px};
use crate::sexy::graphics::ImageCmd;
use crate::sexy::prelude::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// The HD scale.
pub const K: i32 = 4;

/// Upscaled art for one image.
pub struct HdImage {
    pub width: i32,
    pub height: i32,
    pub bits: Vec<u32>,
    /// Rows with no transparency at all (a plain white draw of them is a straight copy).
    opaque_rows: Vec<bool>,
}

impl HdImage {
    pub fn new(width: i32, height: i32, bits: Vec<u32>) -> HdImage {
        let opaque_rows = if width > 0 { bits.chunks(width as usize).map(|r| r.iter().all(|p| p >> 24 == 0xff)).collect() } else { Vec::new() };
        HdImage { width, height, bits, opaque_rows }
    }
}

enum Art {
    Loading,
    Ready(Option<Arc<HdImage>>),
}

/// A load for a worker: the image, its file path (the cache key), the HD file, and the
/// image's size and transparency to check the art against.
struct Job {
    image: Ptr,
    path: String,
    file: PathBuf,
    width: i32,
    height: i32,
    alpha: Vec<u8>,
}

struct Loader {
    jobs: Sender<Job>,
    done: Mutex<Receiver<(Ptr, String, Option<Arc<HdImage>>)>>,
}

impl Loader {
    fn new() -> Loader {
        let (jobs, job_rx) = channel::<Job>();
        let (done_tx, done) = channel();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let n = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
        for _ in 0..n {
            let (rx, tx) = (job_rx.clone(), done_tx.clone());
            std::thread::spawn(move || {
                loop {
                    let job = match rx.lock().unwrap().recv() {
                        Ok(job) => job,
                        Err(_) => return,
                    };
                    let art = load_art(&job);
                    if tx.send((job.image, job.path, art)).is_err() {
                        return;
                    }
                }
            });
        }
        Loader { jobs, done: Mutex::new(done) }
    }
}

fn load_art(job: &Job) -> Option<Arc<HdImage>> {
    let bytes = std::fs::read(&job.file).ok()?;
    let i = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.to_rgba8();
    let (w, h) = (i.width() as i32, i.height() as i32);
    if w != job.width * K || h != job.height * K {
        return None;
    }
    let bits = i.pixels().map(|p| ((p[3] as u32) << 24) | ((p[0] as u32) << 16) | ((p[1] as u32) << 8) | p[2] as u32).collect();
    let art = HdImage::new(w, h, bits);
    alpha_matches(&job.alpha, job.width, job.height, &art).then(|| Arc::new(art))
}

#[derive(Default)]
pub struct HdScreen {
    /// The HD screen is being painted and displayed.
    pub active: bool,
    pub width: i32,
    pub height: i32,
    pub bits: Vec<u32>,
    /// The player asked for HD art (`--hd`); off by default.
    pub enabled: bool,
    /// Painted since the host last uploaded it.
    pub dirty: bool,
    /// Images with a file path allocated since the last frame (their HD art is requested).
    pub created: Vec<Ptr>,
    /// Each tile's calls as last painted (see paint).
    tiles: Vec<u64>,
    /// The game folder's `hd` directory, when it exists (checked once).
    dir: Option<Option<PathBuf>>,
    /// HD art by image (keyed with its file path, since heap slots are reused).
    cache: HashMap<Ptr, (String, Art)>,
    loader: Option<Loader>,
    frames: u32,
}

impl std::fmt::Debug for HdScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HdScreen").field("active", &self.active).field("width", &self.width).field("height", &self.height).finish()
    }
}

impl Clone for HdScreen {
    fn clone(&self) -> Self {
        HdScreen { enabled: self.enabled, ..HdScreen::default() }
    }
}

fn image_of(g: &G, p: Ptr) -> Option<&crate::sexy::image::Image> {
    match &g.obj_ref(p).node {
        Node::Image(i) => Some(i),
        _ => None,
    }
}

impl HdScreen {
    pub fn available(&mut self, g: &G) -> bool {
        if !self.enabled {
            return false;
        }
        self.dir.get_or_insert_with(|| Some(g.vfs.root.join("hd")).filter(|d| d.is_dir())).is_some()
    }

    /// Once a frame: requests the art of newly loaded images, takes in finished loads, and
    /// now and then drops the art of images the game has freed.
    pub fn maintain(&mut self, g: &G) {
        let created = std::mem::take(&mut self.created);
        if !self.available(g) {
            return;
        }
        for p in created {
            self.request(g, p);
        }
        if let Some(loader) = &self.loader {
            let done = loader.done.lock().unwrap();
            while let Ok((p, path, art)) = done.try_recv() {
                if let Some((cached, state)) = self.cache.get_mut(&p)
                    && *cached == path
                    && matches!(state, Art::Loading)
                {
                    *state = Art::Ready(art);
                }
            }
        }
        self.frames = self.frames.wrapping_add(1);
        if self.frames % 300 == 0 {
            self.cache.retain(|&p, (path, _)| g.objs.get(p as usize).and_then(|o| o.as_ref()).is_some_and(|o| matches!(&o.node, Node::Image(i) if i.field_0x4 == *path)));
        }
    }

    /// Queues the HD art of image `p` for loading (once per image and path).
    fn request(&mut self, g: &G, p: Ptr) {
        let Some(img) = image_of(g, p) else { return };
        let path = img.field_0x4.clone();
        if path.is_empty() || self.cache.get(&p).is_some_and(|(cached, _)| *cached == path) {
            return;
        }
        let Some(Some(dir)) = &self.dir else { return };
        let rel = crate::sexy::vfs::key(&path);
        let file = dir.join(format!("{rel}.png"));
        if !file.is_file() {
            self.cache.insert(p, (path, Art::Ready(None)));
            return;
        }
        let job = Job { image: p, path: path.clone(), file, width: img.offset_0x20, height: img.offset_0x24, alpha: img.mBits.iter().map(|b| (b >> 24) as u8).collect() };
        self.cache.insert(p, (path, Art::Loading));
        self.loader.get_or_insert_with(Loader::new).jobs.send(job).ok();
    }

    /// The game changed image `p`'s pixels: its HD art no longer applies.
    pub fn changed(&mut self, g: &G, p: Ptr) {
        if let Some(img) = image_of(g, p)
            && !img.field_0x4.is_empty()
        {
            self.cache.insert(p, (img.field_0x4.clone(), Art::Ready(None)));
        }
    }

    /// The image's HD art if it is loaded (requesting it if nobody has yet).
    fn art(&mut self, g: &G, p: Ptr) -> Option<Arc<HdImage>> {
        let path = &image_of(g, p)?.field_0x4;
        match self.cache.get(&p) {
            Some((cached, Art::Ready(art))) if cached == path => art.clone(),
            Some((cached, Art::Loading)) if cached == path => None,
            _ => {
                self.request(g, p);
                None
            }
        }
    }

    /// Starts painting the HD screen from the current 640x480 one (enlarged), so the parts
    /// not redrawn yet are already in place.
    pub fn activate(&mut self, screen: &[u32], w: i32, h: i32) {
        self.width = w * K;
        self.height = h * K;
        self.bits = vec![0xff00_0000; (self.width * self.height) as usize];
        for y in 0..self.height {
            for x in 0..self.width {
                self.bits[(y * self.width + x) as usize] = screen[((y / K) * w + x / K) as usize] | 0xff00_0000;
            }
        }
        self.tiles.clear();
        self.active = true;
        self.dirty = true;
    }

    /// Paints a frame's recorded blitter calls (in 640x480 coordinates) onto the HD screen.
    /// The screen is split into bands painted in parallel; each band applies every call in
    /// order, so the result is the same as painting them one after another.
    pub fn paint(&mut self, g: &G, cmds: &[ImageCmd]) {
        if cmds.is_empty() {
            return;
        }
        let mut sources: HashMap<Ptr, Source> = HashMap::new();
        for c in cmds {
            let (image, additive) = match *c {
                ImageCmd::Blt { image, draw_mode, .. }
                | ImageCmd::BltMirror { image, draw_mode, .. }
                | ImageCmd::BltF { image, draw_mode, .. }
                | ImageCmd::BltStretched { image, draw_mode, .. }
                | ImageCmd::BltStretchedMirror { image, draw_mode, .. } => (image, draw_mode == 1),
                _ => continue,
            };
            if !sources.contains_key(&image) {
                let art = self.art(g, image);
                let Some(img) = image_of(g, image) else { continue };
                let bits = if art.is_none() { img.mBits.clone() } else { Vec::new() };
                sources.insert(image, Source { art, has_alpha: None, width: img.offset_0x20, height: img.offset_0x24, bits });
            }
            if additive {
                let src = sources.get_mut(&image).unwrap();
                if src.has_alpha.is_none() {
                    src.has_alpha = Some(image_of(g, image).is_some_and(has_alpha));
                }
            }
        }
        let (w, h) = (self.width, self.height);
        let (cols, rows) = (w / (TILE * K), h / (TILE * K));
        // A tile whose calls are the same as when it was last painted comes out the same: it
        // is not painted again. (Each call's art goes into the comparison. An image without
        // art may have changed, so tiles drawing one are always painted.)
        let mut lists = vec![TILE_EMPTY; (cols * rows) as usize];
        for c in cmds {
            let Some(r) = cmd_rect(c) else { continue };
            let (image, cacheable) = match *c {
                ImageCmd::Blt { image, .. } | ImageCmd::BltMirror { image, .. } | ImageCmd::BltF { image, .. } | ImageCmd::BltStretched { image, .. } | ImageCmd::BltStretchedMirror { image, .. } => (image, sources.get(&image).is_some_and(|s| s.art.is_some())),
                _ => (NULL, true),
            };
            let art = sources.get(&image).and_then(|s| s.art.as_ref()).map_or(0, |a| Arc::as_ptr(a) as usize as u64);
            let mut hash = TILE_EMPTY ^ art;
            for b in format!("{c:?}").bytes() {
                hash = (hash ^ b as u64).wrapping_mul(FNV_PRIME);
            }
            for ty in (r.mY / TILE).max(0)..((r.mY + r.mHeight - 1) / TILE + 1).min(rows) {
                for tx in (r.mX / TILE).max(0)..((r.mX + r.mWidth - 1) / TILE + 1).min(cols) {
                    let t = &mut lists[(ty * cols + tx) as usize];
                    *t = if cacheable && *t != TILE_ALWAYS { (*t ^ hash).wrapping_mul(FNV_PRIME) | 1 } else { TILE_ALWAYS };
                }
            }
        }
        self.tiles.resize(lists.len(), TILE_ALWAYS);
        let mut bands: Vec<Vec<(i32, i32)>> = vec![Vec::new(); rows as usize];
        for ty in 0..rows {
            let band = &mut bands[ty as usize];
            for tx in 0..cols {
                let t = (ty * cols + tx) as usize;
                if lists[t] == TILE_EMPTY || (lists[t] != TILE_ALWAYS && lists[t] == self.tiles[t]) {
                    continue;
                }
                self.tiles[t] = lists[t];
                let (x0, x1) = (tx * TILE * K, (tx + 1) * TILE * K);
                match band.last_mut() {
                    Some(run) if run.1 == x0 => run.1 = x1,
                    _ => band.push((x0, x1)),
                }
            }
        }
        if bands.iter().all(|b| b.is_empty()) {
            return;
        }
        let job = PaintJob { bits: std::mem::take(&mut self.bits), width: w, height: h, bands, cmds, sources };
        self.bits = job.run();
        self.dirty = true;
    }
}

/// One frame's painting: the calls, and everything they need from the game.
struct PaintJob<'a> {
    bits: Vec<u32>,
    width: i32,
    height: i32,
    /// The runs of tiles (x0, x1 in HD pixels) to paint in each band of tiles.
    bands: Vec<Vec<(i32, i32)>>,
    cmds: &'a [ImageCmd],
    sources: HashMap<Ptr, Source>,
}

impl PaintJob<'_> {
    /// Paints the bands in parallel; each applies every call in order, so the result is the
    /// same as painting them one after another. Gives the screen back.
    fn run(self) -> Vec<u32> {
        let PaintJob { mut bits, width: w, height: h, bands, cmds, sources } = self;
        let band_rows = TILE * K;
        // (On a pool of threads kept running, one per core, instead of new threads started
        // for every frame.)
        static POOL: std::sync::OnceLock<bevy::tasks::TaskPool> = std::sync::OnceLock::new();
        let pool = POOL.get_or_init(|| {
            let n = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
            bevy::tasks::TaskPoolBuilder::new().num_threads(n).thread_name("HD paint".into()).build()
        });
        let (bands, sources) = (&bands, &sources);
        pool.scope(|scope| {
            for (i, band) in bits.chunks_mut((band_rows * w) as usize).enumerate() {
                if bands[i].is_empty() {
                    continue;
                }
                let y0 = i as i32 * band_rows;
                scope.spawn(async move {
                    for &(x0, x1) in &bands[i] {
                        let mut p = Painter { bits: &mut *band, width: w, x0, x1, y0, y1: (y0 + band_rows).min(h) };
                        for c in cmds {
                            p.apply(sources, c);
                        }
                    }
                });
            }
        });
        bits
    }
}

/// The side of the tiles [`HdScreen::paint`] tracks (in 640x480 pixels).
const TILE: i32 = 16;
const FNV_PRIME: u64 = 0x100_0000_01b3;
/// A tile no call touched (and, in `tiles`, nothing to compare with). A real list is odd.
const TILE_EMPTY: u64 = 0;
/// A tile that is always painted.
const TILE_ALWAYS: u64 = 2;

/// Where a call may draw, in 640x480 pixels.
fn cmd_rect(c: &ImageCmd) -> Option<Rect> {
    use crate::sexy::graphics::FUN_00468430 as intersect;
    let r = match *c {
        ImageCmd::Blt { x, y, src, .. } | ImageCmd::BltMirror { x, y, src, .. } => Rect::new(x, y, src.mWidth, src.mHeight),
        ImageCmd::BltF { x, y, src, clip, .. } => intersect(&Rect::new(x.floor() as i32, y.floor() as i32, src.mWidth + 1, src.mHeight + 1), &clip),
        ImageCmd::BltStretched { dest, clip, .. } | ImageCmd::BltStretchedMirror { dest, clip, .. } => intersect(&dest, &clip),
        ImageCmd::FillRect { rect, .. } => rect,
        ImageCmd::DrawRect { rect, .. } => Rect::new(rect.mX, rect.mY, rect.mWidth + 1, rect.mHeight + 1),
        ImageCmd::DrawLine { x1, y1, x2, y2, .. } => {
            let (x, y) = (x1.min(x2).floor() as i32, y1.min(y2).floor() as i32);
            Rect::new(x, y, (x1 - x2).abs().ceil() as i32 + 2, (y1 - y2).abs().ceil() as i32 + 2)
        }
    };
    (r.mWidth > 0 && r.mHeight > 0).then_some(r)
}

/// An image's HD art (if any) and, for additive draws, `mHasAlpha`.
struct Source {
    art: Option<Arc<HdImage>>,
    has_alpha: Option<bool>,
    /// The image's size, and (without art, to enlarge) a copy of its pixels.
    width: i32,
    height: i32,
    bits: Vec<u32>,
}

/// Paints into rows `y0..y1` of the HD screen (`bits` holds just those rows).
struct Painter<'a> {
    bits: &'a mut [u32],
    width: i32,
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
}

impl Painter<'_> {
    fn bounds(&self) -> Rect {
        Rect::new(self.x0, self.y0, self.x1 - self.x0, self.y1 - self.y0)
    }

    #[inline]
    fn px(&mut self, x: i32, y: i32) -> &mut u32 {
        &mut self.bits[((y - self.y0) * self.width + x) as usize]
    }

    fn apply(&mut self, sources: &HashMap<Ptr, Source>, cmd: &ImageCmd) {
        let k = K as f32;
        match *cmd {
            ImageCmd::Blt { image, x, y, src, color, draw_mode } => {
                let d = Rect::new(x * K, y * K, src.mWidth * K, src.mHeight * K);
                self.quad(sources, image, d, src, d, color, draw_mode, false);
            }
            ImageCmd::BltMirror { image, x, y, src, color, draw_mode } => {
                let d = Rect::new(x * K, y * K, src.mWidth * K, src.mHeight * K);
                self.quad(sources, image, d, src, d, color, draw_mode, true);
            }
            ImageCmd::BltF { image, x, y, src, clip, color, draw_mode } => {
                let d = Rect::new((x * k).round() as i32, (y * k).round() as i32, src.mWidth * K, src.mHeight * K);
                self.quad(sources, image, d, src, scale(clip), color, draw_mode, false);
            }
            ImageCmd::BltStretched { image, dest, src, clip, color, draw_mode, .. } => {
                self.quad(sources, image, scale(dest), src, scale(clip), color, draw_mode, false);
            }
            ImageCmd::BltStretchedMirror { image, dest, src, clip, color, draw_mode, .. } => {
                self.quad(sources, image, scale(dest), src, scale(clip), color, draw_mode, true);
            }
            ImageCmd::FillRect { rect, color, draw_mode } => {
                let r = crate::sexy::graphics::FUN_00468430(&scale(rect), &self.bounds());
                let s = ((color.mAlpha as u32) << 24) | ((color.mRed as u32) << 16) | ((color.mGreen as u32) << 8) | color.mBlue as u32;
                for y in r.mY..r.mY + r.mHeight {
                    for x in r.mX..r.mX + r.mWidth {
                        let d = self.px(x, y);
                        *d = if draw_mode == 1 { additive_px(*d, 0xffff_ffff, color, false) } else { normal_px(*d, s, Color::WHITE) };
                    }
                }
            }
            ImageCmd::DrawRect { rect: r, color, draw_mode } => {
                for (x, y, w, h) in [
                    (r.mX, r.mY, r.mWidth + 1, 1),
                    (r.mX, r.mY + r.mHeight, r.mWidth + 1, 1),
                    (r.mX, r.mY + 1, 1, r.mHeight - 1),
                    (r.mX + r.mWidth, r.mY + 1, 1, r.mHeight - 1),
                ] {
                    self.apply(sources, &ImageCmd::FillRect { rect: Rect::new(x, y, w, h), color, draw_mode });
                }
            }
            ImageCmd::DrawLine { x1, y1, x2, y2, color, draw_mode } => {
                let steps = ((x2 - x1).abs().max((y2 - y1).abs())).ceil().max(1.0) as i32;
                for i in 0..=steps {
                    let t = i as f64 / steps as f64;
                    let x = (x1 + (x2 - x1) * t) as i32;
                    let y = (y1 + (y2 - y1) * t) as i32;
                    self.apply(sources, &ImageCmd::FillRect { rect: Rect::new(x, y, 1, 1), color, draw_mode });
                }
            }
        }
    }

    /// Draws `src` (640x480-scale source coordinates) into the HD rect `dest`, clipped.
    /// Each destination pixel takes the same source pixel and blend as a plain per-pixel
    /// loop (`quad_reference`); the source columns are worked out once per call and the
    /// blend is picked once, outside the loops.
    #[allow(clippy::too_many_arguments)]
    fn quad(&mut self, sources: &HashMap<Ptr, Source>, image: Ptr, dest: Rect, src: Rect, clip: Rect, color: Color, mode: i32, mirror: bool) {
        let Some(source) = sources.get(&image) else { return };
        if dest.mWidth <= 0 || dest.mHeight <= 0 || src.mWidth <= 0 || src.mHeight <= 0 {
            return;
        }
        let area = crate::sexy::graphics::FUN_00468430(&crate::sexy::graphics::FUN_00468430(&dest, &clip), &self.bounds());
        if area.mWidth <= 0 || area.mHeight <= 0 {
            return;
        }
        // The source rect must lie inside the image (cels never read their neighbours).
        let s = crate::sexy::graphics::FUN_00468430(&src, &Rect::new(0, 0, source.width, source.height));
        if s.mWidth <= 0 || s.mHeight <= 0 {
            return;
        }
        let ha = source.has_alpha.unwrap_or(false);
        let (x0, x1) = (area.mX, area.mX + area.mWidth);
        let width = self.width;
        let y0 = self.y0;
        // Runs `px(dest pixel, row)` over the area, row by row; `row(y)` gives each row's
        // per-row value.
        macro_rules! paint {
            ($row:expr, $px:expr) => {{
                for y in area.mY..area.mY + area.mHeight {
                    let r = $row(y);
                    let off = ((y - y0) * width) as usize;
                    let line = &mut self.bits[off + x0 as usize..off + x1 as usize];
                    for (i, d) in line.iter_mut().enumerate() {
                        *d = $px(*d, &r, i);
                    }
                }
            }};
        }
        macro_rules! blend_by_mode {
            ($row:expr, $sample:expr) => {{
                if mode == 1 {
                    paint!($row, |d, r, i| additive_px(d, $sample(r, i), color, ha))
                } else if color == Color::WHITE {
                    paint!($row, |d, r, i| normal_px(d, $sample(r, i), Color::WHITE))
                } else {
                    paint!($row, |d, r, i| normal_px(d, $sample(r, i), color))
                }
            }};
        }
        // Unstretched with HD art: HD pixels map one to one.
        if let Some(a) = &source.art
            && dest.mWidth == src.mWidth * K
            && dest.mHeight == src.mHeight * K
        {
            let (ax0, ax1) = (s.mX * K, (s.mX + s.mWidth) * K - 1);
            let (ay0, ay1) = (s.mY * K, (s.mY + s.mHeight) * K - 1);
            let cols: Vec<usize> = (x0..x1)
                .map(|x| {
                    let off = x - dest.mX;
                    (if mirror { (src.mX + src.mWidth) * K - 1 - off } else { src.mX * K + off }).clamp(ax0, ax1) as usize
                })
                .collect();
            let bits = &a.bits;
            let row = |y: i32| ((src.mY * K + y - dest.mY).clamp(ay0, ay1) * a.width) as usize;
            // Usually no column is clamped: then each row reads one run of the art,
            // forwards or (mirrored) backwards.
            let n = cols.len();
            let run = if mirror { cols[0] + 1 == cols[n - 1] + n } else { cols[n - 1] + 1 == cols[0] + n };
            if run {
                let c0 = if mirror { cols[n - 1] } else { cols[0] };
                let plain = mode != 1 && color == Color::WHITE;
                macro_rules! runs {
                    ($px:expr) => {{
                        for y in area.mY..area.mY + area.mHeight {
                            let r0 = row(y);
                            let r = r0 + c0;
                            let off = ((y - y0) * width) as usize;
                            let line = &mut self.bits[off + x0 as usize..off + x1 as usize];
                            let art = &bits[r..r + n];
                            // An opaque row drawn plain white: `normal_px` returns the source.
                            if plain && a.opaque_rows[r0 / a.width as usize] {
                                if mirror {
                                    for (d, &p) in line.iter_mut().zip(art.iter().rev()) {
                                        *d = p;
                                    }
                                } else {
                                    line.copy_from_slice(art);
                                }
                                continue;
                            }
                            if mirror {
                                for (d, &p) in line.iter_mut().zip(art.iter().rev()) {
                                    *d = $px(*d, p);
                                }
                            } else {
                                for (d, &p) in line.iter_mut().zip(art) {
                                    *d = $px(*d, p);
                                }
                            }
                        }
                    }};
                }
                // (The two common blends again, with no choices left per pixel for the compiler
                // to keep it from working on several pixels at a time.)
                if mode == 1 {
                    let tint = |v: i32| if color == Color::WHITE { 256 } else { (v * color.mAlpha / 0xff) as u32 };
                    let (tr, tg, tb) = (tint(color.mRed), tint(color.mGreen), tint(color.mBlue));
                    runs!(|d: u32, p: u32| {
                        let a = if ha { p >> 24 } else { 256 };
                        let sr = ((p & 0xff0000) * tr >> 8) * a >> 8;
                        let sg = ((p & 0xff00) * tg >> 8) * a >> 8;
                        let sb = ((p & 0xff) * tb >> 8) * a >> 8;
                        (d & 0xff00_0000) | (((sr + (d & 0xff0000)) >> 16).min(0xff) << 16) | (((sg + (d & 0xff00)) >> 8).min(0xff) << 8) | ((d & 0xff) + sb).min(0xff)
                    });
                } else if color == Color::WHITE {
                    runs!(|d: u32, p: u32| {
                        let a = p >> 24;
                        let mixed = crate::sexy::blit::blend(d, p, a);
                        if a == 0xff { p } else if a == 0 { d } else { mixed }
                    });
                } else {
                    runs!(|d, p| normal_px(d, p, color));
                }
                return;
            }
            let sample = |r: &usize, i: usize| bits[*r + cols[i]];
            blend_by_mode!(row, sample);
            return;
        }
        let (sx_per, sy_per) = (src.mWidth as f32 / dest.mWidth as f32, src.mHeight as f32 / dest.mHeight as f32);
        let us: Vec<f32> = (x0..x1)
            .map(|x| {
                let u = (x - dest.mX) as f32 * sx_per + 0.5 * sx_per;
                if mirror { src.mX as f32 + src.mWidth as f32 - u } else { src.mX as f32 + u }
            })
            .collect();
        let row = |y: i32| src.mY as f32 + (y - dest.mY) as f32 * sy_per + 0.5 * sy_per;
        match &source.art {
            Some(a) => {
                let cols: Vec<usize> = us.iter().map(|&u| ((u * K as f32) as i32).clamp(s.mX * K, (s.mX + s.mWidth) * K - 1) as usize).collect();
                let bits = &a.bits;
                let row = |y: i32| (((row(y) * K as f32) as i32).clamp(s.mY * K, (s.mY + s.mHeight) * K - 1) * a.width) as usize;
                let sample = |r: &usize, i: usize| bits[*r + cols[i]];
                blend_by_mode!(row, sample);
            }
            None => {
                // The bilinear taps and weights of each column and row, worked out once.
                let xs: Vec<Tap> = us.iter().map(|&u| Tap::new(u - 0.5, s.mX, s.mWidth)).collect();
                let row = |y: i32| Tap::new(row(y) - 0.5, s.mY, s.mHeight);
                let w = source.width;
                let sample = |ty: &Tap, i: usize| bilinear_taps(&source.bits, w, &xs[i], ty);
                blend_by_mode!(row, sample);
            }
        }
    }

    /// The per-pixel version `quad` replaced (kept for the test that compares them).
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    fn quad_reference(&mut self, g: &G, sources: &HashMap<Ptr, Source>, image: Ptr, dest: Rect, src: Rect, clip: Rect, color: Color, mode: i32, mirror: bool) {
        let Some(img) = image_of(g, image) else { return };
        if dest.mWidth <= 0 || dest.mHeight <= 0 || src.mWidth <= 0 || src.mHeight <= 0 {
            return;
        }
        let area = crate::sexy::graphics::FUN_00468430(&crate::sexy::graphics::FUN_00468430(&dest, &clip), &self.bounds());
        if area.mWidth <= 0 || area.mHeight <= 0 {
            return;
        }
        // The source rect must lie inside the image (cels never read their neighbours).
        let s = crate::sexy::graphics::FUN_00468430(&src, &Rect::new(0, 0, img.offset_0x20, img.offset_0x24));
        if s.mWidth <= 0 || s.mHeight <= 0 {
            return;
        }
        let source = &sources[&image];
        let ha = source.has_alpha.unwrap_or(false);
        let blend = |d: u32, p: u32| if mode == 1 { additive_px(d, p, color, ha) } else { normal_px(d, p, color) };
        // Unstretched with HD art: HD pixels map one to one.
        if let Some(a) = &source.art
            && dest.mWidth == src.mWidth * K
            && dest.mHeight == src.mHeight * K
        {
            let (ax0, ax1) = (s.mX * K, (s.mX + s.mWidth) * K - 1);
            let (ay0, ay1) = (s.mY * K, (s.mY + s.mHeight) * K - 1);
            for y in area.mY..area.mY + area.mHeight {
                let ay = (src.mY * K + y - dest.mY).clamp(ay0, ay1);
                let row = (ay * a.width) as usize;
                for x in area.mX..area.mX + area.mWidth {
                    let off = x - dest.mX;
                    let ax = if mirror { (src.mX + src.mWidth) * K - 1 - off } else { src.mX * K + off }.clamp(ax0, ax1);
                    let p = a.bits[row + ax as usize];
                    let d = self.px(x, y);
                    *d = blend(*d, p);
                }
            }
            return;
        }
        let (sx_per, sy_per) = (src.mWidth as f32 / dest.mWidth as f32, src.mHeight as f32 / dest.mHeight as f32);
        for y in area.mY..area.mY + area.mHeight {
            let v = src.mY as f32 + (y - dest.mY) as f32 * sy_per + 0.5 * sy_per;
            for x in area.mX..area.mX + area.mWidth {
                let mut u = (x - dest.mX) as f32 * sx_per + 0.5 * sx_per;
                u = if mirror { src.mX as f32 + src.mWidth as f32 - u } else { src.mX as f32 + u };
                let p = match &source.art {
                    Some(a) => {
                        let ax = ((u * K as f32) as i32).clamp(s.mX * K, (s.mX + s.mWidth) * K - 1);
                        let ay = ((v * K as f32) as i32).clamp(s.mY * K, (s.mY + s.mHeight) * K - 1);
                        a.bits[(ay * a.width + ax) as usize]
                    }
                    None => bilinear(&img.mBits, img.offset_0x20, img.offset_0x24, s, u - 0.5, v - 0.5),
                };
                let d = self.px(x, y);
                *d = blend(*d, p);
            }
        }
    }
}

/// The HD art's transparency, averaged over each `K`x`K` block, is close to the image's own
/// (it was made from this image, not from another resource sharing the file or a copy the
/// game changed since).
fn alpha_matches(alpha: &[u8], w: i32, h: i32, art: &HdImage) -> bool {
    if alpha.len() != (w * h) as usize || w == 0 || h == 0 {
        return false;
    }
    let mut diff = 0u64;
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            for dy in 0..K {
                for dx in 0..K {
                    sum += art.bits[((y * K + dy) * art.width + x * K + dx) as usize] >> 24;
                }
            }
            let hd = sum / (K * K) as u32;
            diff += (hd as i64 - alpha[(y * w + x) as usize] as i64).unsigned_abs();
        }
    }
    diff / ((w * h) as u64) < 24
}

fn scale(r: Rect) -> Rect {
    Rect::new(r.mX * K, r.mY * K, r.mWidth * K, r.mHeight * K)
}

/// One axis of a [`bilinear`] sample: the two neighbours and the weight, as it computes them.
struct Tap {
    i0: i32,
    i1: i32,
    f: f32,
    w: u32,
}

impl Tap {
    fn new(u: f32, start: i32, len: i32) -> Tap {
        let u = u.clamp(start as f32, (start + len - 1) as f32);
        let i0 = u.floor() as i32;
        let i1 = (i0 + 1).min(start + len - 1);
        let f = u - i0 as f32;
        Tap { i0, i1, f, w: (f * 256.0) as u32 }
    }
}

/// [`bilinear`] from precomputed taps (the same arithmetic, in the same order).
#[inline]
fn bilinear_taps(bits: &[u32], w: i32, tx: &Tap, ty: &Tap) -> u32 {
    let (x0, x1, y0, y1, fx, fy) = (tx.i0, tx.i1, ty.i0, ty.i1, tx.f, ty.f);
    let (p00, p10) = (bits[(y0 * w + x0) as usize], bits[(y0 * w + x1) as usize]);
    let (p01, p11) = (bits[(y1 * w + x0) as usize], bits[(y1 * w + x1) as usize]);
    if (p00 & p10 & p01 & p11) >> 24 == 0xff {
        let (wx, wy) = (tx.w, ty.w);
        let lerp = |a: u32, b: u32, t: u32| {
            let rb = ((a & 0xff00ff) * (256 - t) + (b & 0xff00ff) * t) >> 8 & 0xff00ff;
            let g = ((a & 0xff00) * (256 - t) + (b & 0xff00) * t) >> 8 & 0xff00;
            rb | g
        };
        return lerp(lerp(p00, p10, wx), lerp(p01, p11, wx), wy) | 0xff00_0000;
    }
    let mut acc = [0f32; 4];
    for (x, y, wt) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x1, y0, fx * (1.0 - fy)), (x0, y1, (1.0 - fx) * fy), (x1, y1, fx * fy)] {
        let p = bits[(y * w + x) as usize];
        let a = (p >> 24) as f32 * wt;
        acc[0] += a;
        acc[1] += ((p >> 16) & 0xff) as f32 * a;
        acc[2] += ((p >> 8) & 0xff) as f32 * a;
        acc[3] += (p & 0xff) as f32 * a;
    }
    if acc[0] <= 0.0 {
        return 0;
    }
    let c = |v: f32| ((v / acc[0]) + 0.5).min(255.0) as u32;
    (((acc[0] + 0.5).min(255.0) as u32) << 24) | (c(acc[1]) << 16) | (c(acc[2]) << 8) | c(acc[3])
}

/// Bilinear sample at (`u`, `v`) (pixel centres at integers), clamped to `rect`; colours are
/// weighted by alpha so transparent pixels leave no dark fringe.
#[cfg(test)]
fn bilinear(bits: &[u32], w: i32, _h: i32, rect: Rect, u: f32, v: f32) -> u32 {
    let u = u.clamp(rect.mX as f32, (rect.mX + rect.mWidth - 1) as f32);
    let v = v.clamp(rect.mY as f32, (rect.mY + rect.mHeight - 1) as f32);
    let (x0, y0) = (u.floor() as i32, v.floor() as i32);
    let x1 = (x0 + 1).min(rect.mX + rect.mWidth - 1);
    let y1 = (y0 + 1).min(rect.mY + rect.mHeight - 1);
    let (fx, fy) = (u - x0 as f32, v - y0 as f32);
    let (p00, p10) = (bits[(y0 * w + x0) as usize], bits[(y0 * w + x1) as usize]);
    let (p01, p11) = (bits[(y1 * w + x0) as usize], bits[(y1 * w + x1) as usize]);
    if (p00 & p10 & p01 & p11) >> 24 == 0xff {
        let (wx, wy) = ((fx * 256.0) as u32, (fy * 256.0) as u32);
        let lerp = |a: u32, b: u32, t: u32| {
            let rb = ((a & 0xff00ff) * (256 - t) + (b & 0xff00ff) * t) >> 8 & 0xff00ff;
            let g = ((a & 0xff00) * (256 - t) + (b & 0xff00) * t) >> 8 & 0xff00;
            rb | g
        };
        return lerp(lerp(p00, p10, wx), lerp(p01, p11, wx), wy) | 0xff00_0000;
    }
    let mut acc = [0f32; 4];
    for (x, y, wt) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x1, y0, fx * (1.0 - fy)), (x0, y1, (1.0 - fx) * fy), (x1, y1, fx * fy)] {
        let p = bits[(y * w + x) as usize];
        let a = (p >> 24) as f32 * wt;
        acc[0] += a;
        acc[1] += ((p >> 16) & 0xff) as f32 * a;
        acc[2] += ((p >> 8) & 0xff) as f32 * a;
        acc[3] += (p & 0xff) as f32 * a;
    }
    if acc[0] <= 0.0 {
        return 0;
    }
    let c = |v: f32| ((v / acc[0]) + 0.5).min(255.0) as u32;
    (((acc[0] + 0.5).min(255.0) as u32) << 24) | (c(acc[1]) << 16) | (c(acc[2]) << 8) | c(acc[3])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sexy::image::Image;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn range(&mut self, lo: i32, hi: i32) -> i32 {
            lo + (self.next() % (hi - lo) as u32) as i32
        }
    }

    fn px(rng: &mut Rng) -> u32 {
        let a = match rng.next() % 4 {
            0 => 0,
            1 => 0xff,
            _ => rng.next() & 0xff,
        };
        (a << 24) | (rng.next() & 0xff_ffff)
    }

    #[test]
    fn quad_matches_per_pixel_loop() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut g = G::default();
        let mut sources = HashMap::new();
        let mut ids = Vec::new();
        for i in 0..6 {
            let (w, h) = (rng.range(1, 40), rng.range(1, 30));
            let mut img = Image::new();
            img.offset_0x20 = w;
            img.offset_0x24 = h;
            img.mBits = (0..w * h).map(|_| px(&mut rng)).collect();
            let p = g.alloc(Obj { vt: None, node: Node::Image(Box::new(img)) });
            let art = (i % 2 == 0).then(|| Arc::new(HdImage::new(w * K, h * K, (0..w * h * K * K).map(|_| if i == 2 || rng.next() % 3 == 0 { 0xff00_0000 | rng.next() } else { px(&mut rng) }).collect())));
            let bits = image_of(&g, p).unwrap().mBits.clone();
            sources.insert(p, Source { art, has_alpha: Some(i % 3 == 0), width: w, height: h, bits });
            ids.push(p);
        }
        let colors = [Color::WHITE, Color { mRed: 255, mGreen: 255, mBlue: 255, mAlpha: 100 }, Color { mRed: 30, mGreen: 200, mBlue: 90, mAlpha: 220 }];
        let (w, h) = (300, 200);
        for round in 0..300 {
            let (band0, band1) = (rng.range(0, h / 2), rng.range(h / 2 + 1, h + 1));
            let init: Vec<u32> = (0..w * (band1 - band0)).map(|_| 0xff00_0000 | rng.next()).collect();
            let (mut a, mut b) = (init.clone(), init);
            for _ in 0..8 {
                let image = ids[rng.range(0, ids.len() as i32) as usize];
                let (iw, ih) = { let i = image_of(&g, image).unwrap(); (i.offset_0x20, i.offset_0x24) };
                let src = Rect::new(rng.range(-5, iw), rng.range(-5, ih), rng.range(-1, iw + 6), rng.range(-1, ih + 6));
                let dest = if rng.next() % 2 == 0 {
                    Rect::new(rng.range(-80, w), rng.range(-80, h), src.mWidth * K, src.mHeight * K)
                } else {
                    Rect::new(rng.range(-80, w), rng.range(-80, h), rng.range(-2, 250), rng.range(-2, 180))
                };
                let clip = Rect::new(rng.range(-20, 100), rng.range(-20, 100), rng.range(0, 320), rng.range(0, 240));
                let color = colors[rng.range(0, 3) as usize];
                let (mode, mirror) = (rng.range(0, 2), rng.next() % 2 == 0);
                Painter { bits: &mut a, width: w, x0: 0, x1: w, y0: band0, y1: band1 }.quad(&sources, image, dest, src, clip, color, mode, mirror);
                Painter { bits: &mut b, width: w, x0: 0, x1: w, y0: band0, y1: band1 }.quad_reference(&g, &sources, image, dest, src, clip, color, mode, mirror);
            }
            assert!(a == b, "round {round} differs");
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::sexy::image::Image;
    /// `cargo test --release --lib bench_full_screen -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_full_screen() {
        let mut g = G::default();
        let mut img = Image::new();
        img.offset_0x20 = 640;
        img.offset_0x24 = 480;
        img.mBits = (0..640 * 480u32).map(|i| 0xff00_0000 | i.wrapping_mul(2654435761) >> 8).collect();
        let p = g.alloc(Obj { vt: None, node: Node::Image(Box::new(img)) });
        let art = Arc::new(HdImage::new(2560, 1920, (0..2560 * 1920u32).map(|i| 0xff00_0000 | i.wrapping_mul(2654435761) >> 8).collect()));
        let mut sources = HashMap::new();
        let pixels = image_of(&g, p).unwrap().mBits.clone();
        sources.insert(p, Source { art: Some(art), has_alpha: Some(false), width: 640, height: 480, bits: pixels.clone() });
        let mut bits = vec![0xff00_0000u32; 2560 * 1920];
        let src = Rect::new(0, 0, 640, 480);
        let d = Rect::new(0, 0, 2560, 1920);
        for (name, newer) in [("reference", false), ("new", true), ("reference", false), ("new", true)] {
            let t = std::time::Instant::now();
            for _ in 0..10 {
                let mut pa = Painter { bits: &mut bits, width: 2560, x0: 0, x1: 2560, y0: 0, y1: 1920 };
                if newer { pa.quad(&sources, p, d, src, d, Color::WHITE, 0, false) } else { pa.quad_reference(&g, &sources, p, d, src, d, Color::WHITE, 0, false) }
            }
            eprintln!("{name}: {:.2} ms per full HD-art screen", t.elapsed().as_secs_f64() * 100.0);
        }
        // Without HD art (bilinear enlargement).
        sources.insert(p, Source { art: None, has_alpha: Some(false), width: 640, height: 480, bits: pixels });
        for (name, newer) in [("reference bilinear", false), ("new bilinear", true)] {
            let t = std::time::Instant::now();
            for _ in 0..3 {
                let mut pa = Painter { bits: &mut bits, width: 2560, x0: 0, x1: 2560, y0: 0, y1: 1920 };
                if newer { pa.quad(&sources, p, d, src, d, Color::WHITE, 0, false) } else { pa.quad_reference(&g, &sources, p, d, src, d, Color::WHITE, 0, false) }
            }
            eprintln!("{name}: {:.2} ms per full screen", t.elapsed().as_secs_f64() * 1000.0 / 3.0);
        }
    }
}
