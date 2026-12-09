//! A picture kept on a host as an attachment (attachmentFiles.ts' `attachmentUrlAtom`): read once with
//! `attachments.get` (an attachment never changes), shared by everything that shows it, and kept a while after (the
//! last [`LINGERING`] of them) so that going back to it doesn't read it again.
//!
//! GPUI draws a texture with no mipmaps, so a generated image of 1024px in a 200px thumbnail would shimmer. A picture is
//! drawn from the copy of it, halved as often as still covers its place, that a browser would sample
//! ([`Kept::for_width`]); the whole picture's pixels are dropped once only smaller copies are shown.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use base64::Engine as _;
use gpui::{
    App, AppContext, Bounds, Context, Corners, Entity, Image, IntoElement, ObjectFit, Pixels,
    RenderImage, Styled, SvgRenderer, WeakEntity, Window, canvas, px,
};
use huntaway_client::Client;
use serde_json::json;

/// How many pictures nothing shows any more are kept.
const LINGERING: usize = 40;

thread_local! {
    /// The pictures this page has, by host and attachment.
    static KEPT: RefCell<HashMap<(String, String), WeakEntity<Kept>>> = RefCell::default();
    static LINGER: RefCell<VecDeque<Entity<Kept>>> = const { RefCell::new(VecDeque::new()) };
}

#[derive(Clone)]
enum State {
    Reading,
    /// Not there any more, or not a picture.
    Gone,
    Read(Arc<Image>, (f32, f32)),
}

/// A picture on its way, read, or gone.
pub struct Kept {
    state: State,
    /// Its copies, by how often they were halved, and those something draws.
    levels: BTreeMap<u32, Arc<RenderImage>>,
    wanted: BTreeSet<u32>,
    making: BTreeSet<u32>,
}

/// Calls `f` once every picture the page shows is read and drawn, or gone: it's marked drawn then, as a press on one that
/// is still being read opens nothing.
pub fn when_read(f: Box<dyn FnOnce()>, window: &Window) {
    window.on_next_frame(move |window, cx| {
        let reading = KEPT.with(|k| {
            k.borrow()
                .values()
                .filter_map(WeakEntity::upgrade)
                .any(|kept| matches!(kept.read(cx).state, State::Reading))
        });
        if reading {
            when_read(f, window);
        } else {
            window.on_next_frame(move |_, _| f());
        }
    });
}

/// How often a picture `width` px wide can be halved and still cover `shown` device px.
fn halvings(width: f32, shown: f32) -> u32 {
    if shown <= 0. || width <= shown {
        return 0;
    }
    (width / shown).log2().floor() as u32
}

/// `full` halved `n` times, each pixel the mean of those it stands for.
fn halved(full: &RenderImage, n: u32) -> Option<Arc<RenderImage>> {
    let size = full.size(0);
    let (w, h) = (size.width.0 as u32, size.height.0 as u32);
    let pixels = image::RgbaImage::from_raw(w, h, full.as_bytes(0)?.to_vec())?;
    let small = image::imageops::thumbnail(&pixels, (w >> n).max(1), (h >> n).max(1));
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(small)])))
}

fn decoded(image: &Image, svg: SvgRenderer) -> Option<(Arc<RenderImage>, (f32, f32))> {
    let full = image.to_image_data(svg).ok()?;
    let size = full.size(0);
    (size.width.0 > 0 && size.height.0 > 0)
        .then_some((full, (size.width.0 as f32, size.height.0 as f32)))
}

impl Kept {
    fn new(cx: &mut Context<Self>) -> Self {
        // What's drawn of it leaves the window's textures with it.
        cx.on_release(|kept, cx| {
            for image in std::mem::take(&mut kept.levels).into_values() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            state: State::Reading,
            levels: BTreeMap::new(),
            wanted: BTreeSet::new(),
            making: BTreeSet::new(),
        }
    }

    /// Attachment `id` (`name`) on `host`: the one this page has, else read now. One that couldn't be read is asked for
    /// again: its host may only have been out of reach.
    pub fn of(client: &Client, host: &str, id: &str, name: &str, cx: &mut App) -> Entity<Self> {
        let key = (host.to_owned(), id.to_owned());
        let had = KEPT.with(|k| k.borrow().get(&key).and_then(WeakEntity::upgrade));
        if let Some(kept) = had.filter(|k| !k.read(cx).gone()) {
            return kept;
        }
        // One this page uploaded needs no reading.
        if let Some(image) = crate::composer::draft::image(host, id) {
            let kept = Self::of_image(image, cx);
            Self::share(key, &kept);
            return kept;
        }
        let call = client.call(host, "attachments.get", json!({ "id": id, "name": name }));
        let format = crate::composer::draft::image_format(name);
        let kept = cx.new(|cx| {
            cx.spawn(async move |this: WeakEntity<Self>, cx| {
                let bytes = call.await.ok().and_then(|a| {
                    let data = a["data"].as_str()?;
                    base64::engine::general_purpose::STANDARD.decode(data).ok()
                });
                let image = format
                    .zip(bytes)
                    .map(|(format, bytes)| Arc::new(Image::from_bytes(format, bytes)));
                let _ = this.update(cx, |kept, cx| kept.read(image, cx));
            })
            .detach();
            Self::new(cx)
        });
        Self::share(key, &kept);
        kept
    }

    fn share(key: (String, String), kept: &Entity<Self>) {
        KEPT.with(|k| {
            let mut k = k.borrow_mut();
            k.retain(|_, w| w.upgrade().is_some());
            k.insert(key, kept.downgrade());
        });
    }

    /// A picture this page has already.
    pub fn of_image(image: Arc<Image>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut kept = Self::new(cx);
            kept.read(Some(image), cx);
            kept
        })
    }

    fn read(&mut self, image: Option<Arc<Image>>, cx: &mut Context<Self>) {
        let Some(image) = image else {
            self.state = State::Gone;
            cx.notify();
            return;
        };
        let (svg, source) = (cx.svg_renderer(), image.clone());
        let decoding = cx.background_spawn(async move { decoded(&source, svg) });
        cx.spawn(async move |this, cx| {
            let full = decoding.await;
            let _ = this.update(cx, |kept, cx| {
                kept.state = match full {
                    Some((full, size)) => {
                        kept.levels.insert(0, full);
                        State::Read(image, size)
                    }
                    None => State::Gone,
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub fn gone(&self) -> bool {
        matches!(self.state, State::Gone)
    }

    /// Its file, once it's read.
    pub fn file(&self) -> Option<Arc<Image>> {
        match &self.state {
            State::Read(image, _) => Some(image.clone()),
            _ => None,
        }
    }

    /// Its width and height in px, once it's read.
    pub fn size(&self) -> Option<(f32, f32)> {
        match self.state {
            State::Read(_, size) => Some(size),
            _ => None,
        }
    }

    /// The copy to draw `shown` device px wide: none until it's made, which notifies.
    fn for_width(&mut self, shown: f32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let State::Read(image, size) = self.state.clone() else {
            return None;
        };
        let n = halvings(size.0, shown);
        self.wanted.insert(n);
        if let Some(made) = self.levels.get(&n) {
            return Some(made.clone());
        }
        if self.making.insert(n) {
            let (svg, full) = (cx.svg_renderer(), self.levels.get(&0).cloned());
            let making = cx.background_spawn(async move {
                let full = full.or_else(|| decoded(&image, svg).map(|(full, _)| full))?;
                if n == 0 { Some(full) } else { halved(&full, n) }
            });
            cx.spawn(async move |this, cx| {
                let made = making.await;
                let _ = this.update(cx, |kept, cx| {
                    kept.making.remove(&n);
                    if let Some(made) = made {
                        kept.levels.insert(n, made);
                    }
                    if !kept.wanted.contains(&0) {
                        kept.levels.remove(&0);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        // Another size of it meanwhile, as the window is made larger.
        let drawn = |l: &&u32| self.wanted.contains(l);
        self.levels
            .keys()
            .find(drawn)
            .and_then(|l| self.levels.get(l).cloned())
    }
}

/// What shows a picture: dropped, it leaves the picture among those kept a while.
pub struct Held(pub Entity<Kept>);

impl Drop for Held {
    fn drop(&mut self) {
        // Not while the page itself goes (its thread's storage with it).
        let _ = LINGER.try_with(|l| {
            if let Ok(mut l) = l.try_borrow_mut() {
                l.retain(|k| k != &self.0);
                l.push_back(self.0.clone());
                while l.len() > LINGERING {
                    l.pop_front();
                }
            }
        });
    }
}

/// `kept` drawn in its box (style it), its corners `radius` round.
pub fn picture(kept: &Entity<Kept>, fit: ObjectFit, radius: f32) -> impl IntoElement + Styled {
    let kept = kept.clone();
    canvas(
        move |bounds: Bounds<Pixels>, window, cx| {
            let (w, h) = kept.read(cx).size()?;
            let size = gpui::size((w as i32).into(), (h as i32).into());
            let place = fit.get_bounds(bounds, size);
            let shown = f32::from(place.size.width) * window.scale_factor();
            let image = kept.update(cx, |k, cx| k.for_width(shown, cx))?;
            Some((image, place))
        },
        move |bounds, drawn, window, _| {
            if let Some((image, place)) = drawn
                && let Err(e) =
                    window.paint_image(bounds, place, Corners::all(px(radius)), image, 0, false)
            {
                log::warn!("a picture wasn't drawn: {e:#}");
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_halved_while_it_still_covers_its_place() {
        assert_eq!(halvings(1024., 1024.), 0);
        assert_eq!(halvings(1024., 513.), 0);
        assert_eq!(halvings(1024., 512.), 1);
        assert_eq!(halvings(1024., 208.), 2);
        assert_eq!(halvings(1., 208.), 0);
        assert_eq!(halvings(1024., 0.), 0);
    }

    #[test]
    fn a_halved_picture_has_the_mean_of_its_pixels() {
        let pixels = image::RgbaImage::from_fn(4, 2, |x, _| {
            image::Rgba([if x % 2 == 0 { 0 } else { 200 }, 0, 0, 255])
        });
        let full = RenderImage::new(vec![image::Frame::new(pixels)]);
        let small = halved(&full, 1).expect("a picture");
        assert_eq!((small.size(0).width.0, small.size(0).height.0), (2, 1));
        assert_eq!(
            small.as_bytes(0).expect("its pixels"),
            [100, 0, 0, 255, 100, 0, 0, 255]
        );
    }
}
