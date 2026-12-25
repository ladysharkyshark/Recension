//! Loads covers while the window stays responsive, and forgets them again.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, ObjectFit, Pixels, RenderImage, Rgba,
    Window, div, fill, img, px, relative, rgb,
};
use image::{Frame, RgbImage, RgbaImage};
use recension_engine::core::library::Library;
use recension_engine::covers::{self, Covers};

/// How many covers to load at once. More would only wait for the disk.
const MOST_AT_ONCE: usize = 4;

/// How many covers can wait. Fast scrolling asks for many that are out of sight
/// again before their turn.
const MOST_WAITING: usize = 200;

/// How much memory covers may use. The graphics card has a copy of each, so it's
/// twice this. A 5K screen full of them needs 37 MB.
const MOST_BYTES: usize = 48 << 20;

/// How much is left after forgetting some. Finding the oldest ones takes a
/// while, so this keeps it from happening for every new cover.
const KEPT_BYTES: usize = 40 << 20;

/// How much white text stands out from a cover's colour.
const CONTRAST: f32 = 7.;

/// An album's position, and the size of its cover in pixels.
type Key = (usize, u32);

/// The covers that are in memory or on their way there.
#[derive(Default)]
pub struct CoverStore {
    library: Arc<Library>,
    covers: Option<Arc<Covers>>,
    known: HashMap<Key, Known>,
    /// How much memory they use.
    bytes: usize,
    /// The next one is the last one.
    waiting: Vec<Key>,
    loading: usize,
    /// Albums before this one have a small cover on disk.
    prepared: usize,
    /// The size to prepare, which is the one that was needed first.
    usual_size: Option<u32>,
    /// Increases with every use of a cover.
    clock: u64,
    /// Increases with every new library.
    generation: u64,
}

/// The cover of the album at this position arrived.
pub struct Loaded(pub usize);

impl EventEmitter<Loaded> for CoverStore {}

struct Known {
    cover: Cover,
    last_used: u64,
}

/// What there is to show for a cover.
#[derive(Clone)]
pub enum Cover {
    /// It may still come.
    Loading,
    /// There's none, or it's damaged.
    Missing,
    Ready(Picture),
}

#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    /// Dark enough for white text.
    pub color: Rgba,
}

impl CoverStore {
    /// Forgets everything and starts over with another library.
    pub fn set_library(
        &mut self,
        library: Arc<Library>,
        covers: Arc<Covers>,
        cx: &mut Context<Self>,
    ) {
        *self = Self {
            library,
            covers: Some(Arc::clone(&covers)),
            // Loading still counts, because those can't be stopped.
            loading: self.loading,
            usual_size: self.usual_size,
            generation: self.generation + 1,
            ..Self::default()
        };
        // If this fails, it can try again next time.
        let clean = cx.background_spawn(async move { drop(covers.clean()) });
        clean.detach();
        self.load_next(cx);
    }

    /// The cover of an album, `size` pixels large. If it isn't there yet, this
    /// loads it and notifies.
    pub fn get(&mut self, album: usize, size: Pixels, scale: f32, cx: &mut Context<Self>) -> Cover {
        let size = (f32::from(size) * scale).ceil() as u32;
        self.usual_size.get_or_insert(size);
        self.clock += 1;
        let key = (album, size);
        if let Some(known) = self.known.get_mut(&key) {
            known.last_used = self.clock;
            return known.cover.clone();
        }
        self.remember(key, Cover::Loading);
        self.waiting.push(key);
        if self.waiting.len() > MOST_WAITING {
            let forgotten = self.waiting.remove(0);
            self.known.remove(&forgotten);
        }
        self.load_next(cx);
        Cover::Loading
    }

    /// The cover in whatever size there is.
    pub fn any_size(&self, album: usize) -> Option<Picture> {
        let ready = self.known.iter().filter(|((of, _), _)| *of == album);
        ready
            .filter_map(|((_, size), known)| match &known.cover {
                Cover::Ready(picture) => Some((size, picture)),
                _ => None,
            })
            .max_by_key(|(size, _)| **size)
            .map(|(_, picture)| picture.clone())
    }

    fn remember(&mut self, key: Key, cover: Cover) {
        let last_used = self.known.get(&key).map_or(self.clock, |old| old.last_used);
        self.known.insert(key, Known { cover, last_used });
    }

    fn load_next(&mut self, cx: &mut Context<Self>) {
        while self.loading < MOST_AT_ONCE
            && let Some(covers) = &self.covers
            && let Some(key) = self.waiting.pop()
        {
            let (album, size) = key;
            let covers = Arc::clone(covers);
            let sources = self.library.cover_sources(&self.library.albums()[album]);
            let load = cx.background_spawn(async move {
                // To fix a damaged cover, look at the list of problems.
                let picture = covers.get(&sources, size).ok().flatten();
                picture.map_or(Cover::Missing, |picture| Cover::Ready(prepare(&picture)))
            });
            self.loading += 1;
            let generation = self.generation;
            cx.spawn(async move |this, cx| {
                let cover = load.await;
                let _ = this.update(cx, |this, cx| {
                    this.loading -= 1;
                    if this.generation == generation {
                        if let Cover::Ready(picture) = &cover {
                            this.bytes += bytes(picture);
                        }
                        this.remember(key, cover);
                        if this.bytes > MOST_BYTES {
                            this.forget_old_ones();
                        }
                    }
                    this.load_next(cx);
                    cx.emit(Loaded(album));
                });
            })
            .detach();
        }
        if self.loading == 0 && self.waiting.is_empty() {
            self.prepare_next(cx);
        }
    }

    /// Makes a small cover for an album that nobody has looked at yet.
    fn prepare_next(&mut self, cx: &mut Context<Self>) {
        let (Some(covers), Some(size), Some(album)) = (
            &self.covers,
            self.usual_size,
            self.library.albums().get(self.prepared),
        ) else {
            return;
        };
        let covers = Arc::clone(covers);
        let sources = self.library.cover_sources(album);
        let prepare = cx.background_spawn(async move { drop(covers.prepare(&sources, size)) });
        self.prepared += 1;
        self.loading += 1;
        cx.spawn(async move |this, cx| {
            prepare.await;
            let _ = this.update(cx, |this, cx| {
                this.loading -= 1;
                this.load_next(cx);
            });
        })
        .detach();
    }

    fn forget_old_ones(&mut self) {
        let mut ready: Vec<_> = self
            .known
            .iter()
            .filter_map(|(&key, known)| match &known.cover {
                Cover::Ready(picture) => Some((known.last_used, key, bytes(picture))),
                _ => None,
            })
            .collect();
        ready.sort_unstable();
        for (_, key, bytes) in ready {
            if self.bytes <= KEPT_BYTES {
                break;
            }
            self.known.remove(&key);
            self.bytes -= bytes;
        }
    }
}

fn bytes(picture: &Picture) -> usize {
    picture.image.as_bytes(0).map_or(0, <[u8]>::len)
}

/// Turns a picture into what the graphics card wants.
pub fn prepare(picture: &RgbImage) -> Picture {
    let [red, green, blue] = covers::accent(picture, CONTRAST).map(u32::from);
    let (width, height) = picture.dimensions();
    let bgra = picture
        .pixels()
        .flat_map(|pixel| [pixel.0[2], pixel.0[1], pixel.0[0], 255])
        .collect();
    let bgra = RgbaImage::from_raw(width, height, bgra).expect("four bytes for each pixel");
    Picture {
        image: Arc::new(RenderImage::new([Frame::new(bgra)])),
        color: rgb(red << 16 | green << 8 | blue),
    }
}

/// The cover of an album, as far as it's there.
pub fn find(
    store: &Entity<CoverStore>,
    album: usize,
    size: Pixels,
    window: &Window,
    cx: &mut App,
) -> Cover {
    let scale = window.scale_factor();
    store.update(cx, |store, cx| store.get(album, size, scale, cx))
}

/// Paints a cover without an element. Missing ones need [`draw`].
pub fn paint(cover: &Cover, square: Bounds<Pixels>, window: &mut Window, cx: &App) {
    match cover {
        Cover::Loading => {
            window.paint_quad(fill(square, cx.theme().muted).corner_radii(px(4.)));
        }
        Cover::Ready(Picture { image, .. }) => {
            let inside = ObjectFit::Contain.get_bounds(square, image.size(0));
            // This only fails if it's too large for the graphics card.
            let _ = window.paint_image(square, inside, px(4.).into(), Arc::clone(image), 0, false);
        }
        Cover::Missing => {}
    }
}

/// Draws the cover of an album as a square.
pub fn render(
    store: &Entity<CoverStore>,
    album: usize,
    size: Pixels,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let cover = find(store, album, size, window, cx);
    draw(&cover, size, cx)
}

pub fn draw(cover: &Cover, size: Pixels, cx: &App) -> AnyElement {
    let square = div().size(size).flex_none().rounded(px(4.));
    match cover {
        Cover::Loading => square.bg(cx.theme().muted),
        Cover::Ready(picture) => square.child(
            img(Arc::clone(&picture.image))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .rounded(px(4.)),
        ),
        Cover::Missing => square
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_dashed()
            .border_color(cx.theme().muted_foreground)
            .text_color(cx.theme().muted_foreground)
            .child(
                Icon::new(gpui_kit::assets::IconName::Image)
                    .w(relative(0.25))
                    .h(relative(0.25)),
            ),
    }
    .into_any_element()
}

#[cfg(test)]
impl CoverStore {
    /// How many covers are in memory.
    pub fn ready(&self) -> usize {
        let is_ready = |known: &&Known| matches!(known.cover, Cover::Ready(_));
        self.known.values().filter(is_ready).count()
    }
}
