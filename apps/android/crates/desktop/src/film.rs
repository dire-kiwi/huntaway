//! Pictures that keep coming, the last of them shown: a page that is streamed, or somebody's desktop.

use std::collections::VecDeque;

use huntaway_client::Wake;
use rune::{El, Image, ImageCache, SurfaceFit, el};

#[derive(Default)]
pub struct Film {
    cache: Option<ImageCache>,
    /// Those that are still being decoded, off this thread.
    next: VecDeque<Image>,
    shown: Option<Image>,
}

/// What came of the pictures since the last time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turned {
    /// So many are read, or can't be.
    pub done: usize,
    pub changed: bool,
}

impl Film {
    pub fn put(&mut self, bytes: Vec<u8>, wake: Wake) {
        let image = self.cache.get_or_insert_with(|| ImageCache::new(wake)).load(bytes);
        self.next.push_back(image);
    }

    pub fn turn(&mut self) -> Turned {
        let mut turned = Turned::default();
        while let Some(image) = self.next.pop_front_if(|image| image.size().is_some() || image.error().is_some()) {
            turned.done += 1;
            if image.size().is_some() {
                self.shown = Some(image);
                turned.changed = true;
            }
        }
        turned
    }

    /// How large the picture is, once there is one.
    pub fn size(&self) -> Option<(f32, f32)> {
        self.shown.as_ref()?.size().map(|[w, h]| (w as f32, h as f32))
    }

    /// The whole picture, as large as its place lets it be.
    pub fn view(&self) -> Option<El> {
        Some(el().pixels_fit(self.shown.as_ref()?.pixels(), SurfaceFit::Fit))
    }
}

/// The place in a picture of `size` that is at `x`, `y` of the `room` it is shown in; nothing beside it.
pub fn place(size: (f32, f32), room: (f32, f32), (x, y): (f32, f32)) -> Option<(f32, f32)> {
    let by = (room.0 / size.0).min(room.1 / size.1);
    let at = ((x - (room.0 - size.0 * by) / 2.0) / by, (y - (room.1 - size.1 * by) / 2.0) / by);
    ((0.0..=size.0).contains(&at.0) && (0.0..=size.1).contains(&at.1)).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_in_a_picture_that_is_made_to_fit() {
        assert_eq!(place((100.0, 50.0), (200.0, 200.0), (0.0, 50.0)), Some((0.0, 0.0)));
        assert_eq!(place((100.0, 50.0), (200.0, 200.0), (200.0, 150.0)), Some((100.0, 50.0)));
        assert_eq!(place((100.0, 50.0), (200.0, 200.0), (10.0, 49.0)), None);
    }
}
