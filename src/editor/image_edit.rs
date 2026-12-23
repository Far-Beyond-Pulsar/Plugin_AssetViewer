//! The image editor's changes and their undo entries.
//!
//! A turn, a mirror and an inversion are kept as what they are and undone by
//! doing the opposite; everything else keeps the image it replaced. The
//! document's history bounds what the kept images take
//! ([`plugin_editor_api::UndoEntry::bytes`]).

/// Width, height and RGBA8 pixels.
pub type Image = (u32, u32, Vec<u8>);

/// A change that loses nothing: another one takes it back exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reversible {
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
    Invert,
}

impl Reversible {
    pub fn inverse(self) -> Self {
        match self {
            Self::RotateCw => Self::RotateCcw,
            Self::RotateCcw => Self::RotateCw,
            Self::FlipH | Self::FlipV | Self::Invert => self,
        }
    }

    pub fn apply(self, image: &mut Image) {
        let (w, h, pixels) = image;
        let row = *w as usize * 4;
        if pixels.is_empty() || row == 0 {
            return;
        }
        match self {
            Self::RotateCw => {
                *pixels = gather(
                    pixels,
                    (0..*w).flat_map(|x| (0..*h).rev().map(move |y| (x, y))),
                    *w,
                );
                std::mem::swap(w, h);
            }
            Self::RotateCcw => {
                *pixels = gather(
                    pixels,
                    (0..*w).rev().flat_map(|x| (0..*h).map(move |y| (x, y))),
                    *w,
                );
                std::mem::swap(w, h);
            }
            Self::FlipH => {
                for line in pixels.chunks_exact_mut(row) {
                    let (texels, _) = line.as_chunks_mut::<4>();
                    texels.reverse();
                }
            }
            Self::FlipV => {
                let height = *h as usize;
                let (top, bottom) = pixels.split_at_mut(height / 2 * row);
                let bottom = &mut bottom[(height % 2) * row..];
                for (a, b) in top
                    .chunks_exact_mut(row)
                    .zip(bottom.chunks_exact_mut(row).rev())
                {
                    a.swap_with_slice(b);
                }
            }
            Self::Invert => {
                for texel in pixels.chunks_exact_mut(4) {
                    for value in &mut texel[..3] {
                        *value = 255 - *value;
                    }
                }
            }
        }
    }
}

/// The texels at `at`, in order, from an image `w` wide.
fn gather(pixels: &[u8], at: impl Iterator<Item = (u32, u32)>, w: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len());
    for (x, y) in at {
        let i = (y as usize * w as usize + x as usize) * 4;
        out.extend_from_slice(&pixels[i..i + 4]);
    }
    out
}

/// One image edit: how to get to the other side of it (before it, until it is
/// undone; after it, until it is redone).
#[derive(Debug)]
pub enum ImageEdit {
    /// The image on the other side.
    Image(Image),
    /// What leads there.
    Reversible(Reversible),
}

impl ImageEdit {
    /// Take `image` to the other side of the edit, and make this entry lead
    /// back.
    pub fn step(&mut self, image: &mut Image) {
        match self {
            Self::Image(other) => std::mem::swap(other, image),
            Self::Reversible(change) => {
                change.apply(image);
                *change = change.inverse();
            }
        }
    }
}

impl plugin_editor_api::UndoEntry for ImageEdit {
    fn bytes(&self) -> usize {
        match self {
            Self::Image((_, _, pixels)) => pixels.len(),
            Self::Reversible(_) => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use plugin_editor_api::UndoEntry;

    use super::*;

    /// A 3x3 or 3x2 image whose texels are all different.
    fn image(h: u32) -> Image {
        let pixels = (0..3 * h).flat_map(|i| [i as u8, 100 + i as u8, 7, 9]);
        (3, h, pixels.collect())
    }

    fn reds((_, _, pixels): &Image) -> Vec<u8> {
        pixels.chunks_exact(4).map(|t| t[0]).collect()
    }

    fn after(change: Reversible) -> (u32, u32, Vec<u8>) {
        let mut turned = image(2);
        change.apply(&mut turned);
        (turned.0, turned.1, reds(&turned))
    }

    #[test]
    fn each_change_puts_the_texels_where_it_says() {
        // 0 1 2
        // 3 4 5
        assert_eq!(after(Reversible::RotateCw), (2, 3, vec![3, 0, 4, 1, 5, 2]));
        assert_eq!(after(Reversible::RotateCcw), (2, 3, vec![2, 5, 1, 4, 0, 3]));
        assert_eq!(after(Reversible::FlipH), (3, 2, vec![2, 1, 0, 5, 4, 3]));
        assert_eq!(after(Reversible::FlipV), (3, 2, vec![3, 4, 5, 0, 1, 2]));
        let mut inverted = image(2);
        Reversible::Invert.apply(&mut inverted);
        assert_eq!(inverted.2[..4], [255, 155, 248, 9], "alpha stays");
    }

    #[test]
    fn undo_and_redo_step_back_and_forth_without_a_copy() {
        for change in [
            Reversible::RotateCw,
            Reversible::RotateCcw,
            Reversible::FlipH,
            Reversible::FlipV,
            Reversible::Invert,
        ] {
            for h in [2, 3] {
                let before = image(h);
                let mut shown = before.clone();
                change.apply(&mut shown);
                let changed = shown.clone();
                let mut edit = ImageEdit::Reversible(change.inverse());
                assert_eq!(edit.bytes(), 0);
                edit.step(&mut shown);
                assert_eq!(shown, before, "{change:?} undone");
                edit.step(&mut shown);
                assert_eq!(shown, changed, "{change:?} redone");
            }
        }
    }

    #[test]
    fn a_kept_image_says_what_it_holds() {
        let (before, mut shown) = (image(3), image(2));
        let mut edit = ImageEdit::Image(before.clone());
        assert_eq!(edit.bytes(), 36);
        edit.step(&mut shown);
        assert_eq!(shown, before);
        assert_eq!(edit.bytes(), 24);
    }
}
