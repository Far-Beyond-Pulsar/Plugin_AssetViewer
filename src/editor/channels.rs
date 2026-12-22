//! Channel viewing, splitting and packing: the pixel work, with no UI.
//!
//! Values are copied byte for byte: nothing here applies or removes gamma, so
//! a data channel (roughness, occlusion, a mask) keeps the numbers it had.
//! The one place colour space matters is resampling a source of another size:
//! colour is averaged as light (decoded from sRGB, filtered, encoded again),
//! data is averaged as stored. Alpha is always data.

use image::{imageops, DynamicImage, GrayImage, ImageBuffer, Luma, RgbImage, RgbaImage};

/// Channel letters, in texel order.
pub const LETTERS: [&str; 4] = ["R", "G", "B", "A"];

/// The longer side of a pack preview.
pub const PREVIEW_SIZE: u32 = 1024;

/// An image as 8-bit RGBA.
#[derive(Clone)]
pub struct Texels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A decoded source file.
#[derive(Clone)]
pub struct Source {
    pub texels: Texels,
    /// The size of the file, which `texels` may be smaller than.
    pub full_size: (u32, u32),
    pub has_alpha: bool,
    /// The file holds more than 8 bits a channel.
    pub deep: bool,
}

impl Source {
    pub fn from_image(image: &DynamicImage) -> Self {
        let color = image.color();
        let rgba = image.to_rgba8();
        let (width, height) = rgba.dimensions();
        Self {
            texels: Texels {
                width,
                height,
                rgba: rgba.into_raw(),
            },
            full_size: (width, height),
            has_alpha: color.has_alpha(),
            deep: color.bytes_per_pixel() > color.channel_count(),
        }
    }

    /// The same image with its longer side at most `cap`, for previews.
    /// `color` says its RGB is averaged as light.
    pub fn shrunk(self, cap: u32, color: bool) -> Self {
        let longer = self.texels.width.max(self.texels.height);
        if longer <= cap {
            return self;
        }
        let scale = |side: u32| ((side as u64 * cap as u64 / longer as u64) as u32).max(1);
        let size = (scale(self.texels.width), scale(self.texels.height));
        let planes: [Vec<u8>; 4] =
            std::array::from_fn(|c| plane(&self.texels, c, size, color && c < 3));
        let mut rgba = Vec::with_capacity(planes[0].len() * 4);
        for i in 0..planes[0].len() {
            rgba.extend(planes.iter().map(|plane| plane[i]));
        }
        Self {
            texels: Texels {
                width: size.0,
                height: size.1,
                rgba,
            },
            ..self
        }
    }
}

fn to_light(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn from_light(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// Channel `channel` of `texels` at `size`.
fn plane(texels: &Texels, channel: usize, size: (u32, u32), as_light: bool) -> Vec<u8> {
    let values = texels.rgba.iter().skip(channel).step_by(4);
    if (texels.width, texels.height) == size {
        return values.copied().collect();
    }
    let values: Vec<f32> = values
        .map(|&v| {
            let v = v as f32 / 255.0;
            if as_light {
                to_light(v)
            } else {
                v
            }
        })
        .collect();
    let source: ImageBuffer<Luma<f32>, Vec<f32>> =
        ImageBuffer::from_raw(texels.width, texels.height, values).expect("one value per texel");
    imageops::resize(&source, size.0, size.1, imageops::FilterType::Triangle)
        .into_raw()
        .into_iter()
        .map(|v| {
            let v = v.clamp(0.0, 1.0);
            let v = if as_light { from_light(v) } else { v };
            (v * 255.0).round() as u8
        })
        .collect()
}

// ── Viewing ─────────────────────────────────────────────────────────────────

/// Which channels the viewport shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewChannels(pub [bool; 4]);

impl Default for ViewChannels {
    fn default() -> Self {
        Self([true; 4])
    }
}

impl ViewChannels {
    /// Show only `channel`.
    pub fn solo(&mut self, channel: usize) {
        self.0 = std::array::from_fn(|c| c == channel);
    }

    /// Add `channel` to what is shown, or take it away; never the last one.
    pub fn toggle(&mut self, channel: usize) {
        let mut next = self.0;
        next[channel] = !next[channel];
        if next.contains(&true) {
            self.0 = next;
        }
    }

    /// `shown[i] = dot(rows[i], texel) + bias[i]`. One channel alone (alpha
    /// too) is shown as grey; without alpha the image is opaque.
    pub fn transform(&self) -> ViewTransform {
        let mut transform = ViewTransform::default();
        let shown: Vec<usize> = (0..4).filter(|&c| self.0[c]).collect();
        if let [only] = shown[..] {
            for row in transform.rows.iter_mut().take(3) {
                row[only] = 1.0;
            }
            transform.bias[3] = 1.0;
            return transform;
        }
        for c in shown {
            transform.rows[c][c] = 1.0;
        }
        if !self.0[3] {
            transform.bias[3] = 1.0;
        }
        transform
    }
}

/// The viewport shader's uniform.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ViewTransform {
    pub rows: [[f32; 4]; 4],
    pub bias: [f32; 4],
}

// ── Packing ─────────────────────────────────────────────────────────────────

/// How one channel of a packed texture is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The source's channel to copy.
    pub channel: usize,
    pub invert: bool,
    /// The value written when the slot has no source.
    pub constant: u8,
}

/// A common packing, by what each output channel holds.
pub struct Preset {
    /// Translation key of the preset's name.
    pub name: &'static str,
    /// Translation keys of what R, G, B and A hold.
    pub labels: [&'static str; 4],
    pub slots: [Slot; 4],
    /// The output's RGB is colour (sRGB), not data.
    pub color: bool,
    /// R, G and B usually come from one texture.
    pub rgb_together: bool,
}

const fn slot(channel: usize, invert: bool, constant: u8) -> Slot {
    Slot {
        channel,
        invert,
        constant,
    }
}

const PLAIN_LABELS: [&str; 4] = [
    "AssetViewer.Slot.Red",
    "AssetViewer.Slot.Green",
    "AssetViewer.Slot.Blue",
    "AssetViewer.Slot.Alpha",
];

pub const PRESETS: [Preset; 5] = [
    Preset {
        name: "AssetViewer.Preset.Custom",
        labels: PLAIN_LABELS,
        slots: [
            slot(0, false, 0),
            slot(1, false, 0),
            slot(2, false, 0),
            slot(3, false, 255),
        ],
        color: false,
        rgb_together: false,
    },
    Preset {
        name: "AssetViewer.Preset.OcclusionRoughnessMetalness",
        labels: [
            "AssetViewer.Slot.Occlusion",
            "AssetViewer.Slot.Roughness",
            "AssetViewer.Slot.Metalness",
            "AssetViewer.Slot.Alpha",
        ],
        slots: [
            slot(0, false, 255),
            slot(0, false, 128),
            slot(0, false, 0),
            slot(0, false, 255),
        ],
        color: false,
        rgb_together: false,
    },
    Preset {
        name: "AssetViewer.Preset.MetalnessOcclusionDetailSmoothness",
        labels: [
            "AssetViewer.Slot.Metalness",
            "AssetViewer.Slot.Occlusion",
            "AssetViewer.Slot.Detail",
            "AssetViewer.Slot.Smoothness",
        ],
        slots: [
            slot(0, false, 0),
            slot(0, false, 255),
            slot(0, false, 255),
            // Smoothness is usually made from a roughness texture.
            slot(0, true, 128),
        ],
        color: false,
        rgb_together: false,
    },
    Preset {
        name: "AssetViewer.Preset.ColourOpacity",
        labels: [
            "AssetViewer.Slot.Red",
            "AssetViewer.Slot.Green",
            "AssetViewer.Slot.Blue",
            "AssetViewer.Slot.Opacity",
        ],
        slots: [
            slot(0, false, 255),
            slot(1, false, 255),
            slot(2, false, 255),
            slot(0, false, 255),
        ],
        color: true,
        rgb_together: true,
    },
    Preset {
        name: "AssetViewer.Preset.FlipNormalGreen",
        labels: PLAIN_LABELS,
        slots: [
            slot(0, false, 128),
            slot(1, true, 128),
            slot(2, false, 255),
            slot(3, false, 255),
        ],
        color: false,
        rgb_together: true,
    },
];

/// The size a pack of these sources has: that of the largest.
pub fn pack_size(sources: &[Option<&Source>; 4]) -> Option<(u32, u32)> {
    sources
        .iter()
        .flatten()
        .map(|source| source.full_size)
        .max_by_key(|&(w, h)| w as u64 * h as u64)
}

/// Pack `slots` from `sources` (one per output channel) at `size`. `color`
/// says the output's RGB is colour.
pub fn pack(
    slots: &[Slot; 4],
    sources: &[Option<&Source>; 4],
    size: (u32, u32),
    color: bool,
) -> Texels {
    let count = size.0 as usize * size.1 as usize;
    let mut rgba = vec![0u8; count * 4];
    for (out, (slot, source)) in slots.iter().zip(sources).enumerate() {
        let values = match source {
            Some(source) => {
                let as_light = color && out < 3 && slot.channel < 3;
                let mut values = plane(&source.texels, slot.channel, size, as_light);
                if slot.invert {
                    for value in &mut values {
                        *value = 255 - *value;
                    }
                }
                values
            }
            None => vec![slot.constant; count],
        };
        for (texel, value) in rgba.chunks_exact_mut(4).zip(values) {
            texel[out] = value;
        }
    }
    Texels {
        width: size.0,
        height: size.1,
        rgba,
    }
}

/// A packed image as it is written: without an alpha channel when alpha is
/// the constant 255.
pub fn packed_image(packed: Texels, keep_alpha: bool) -> Result<DynamicImage, String> {
    let image = RgbaImage::from_raw(packed.width, packed.height, packed.rgba)
        .ok_or("the packed image has the wrong size")?;
    let image = DynamicImage::ImageRgba8(image);
    Ok(if keep_alpha {
        image
    } else {
        let rgb: RgbImage = image.to_rgb8();
        DynamicImage::ImageRgb8(rgb)
    })
}

/// One grey image per channel of `source`: R, G, B, and A if the file has it.
pub fn split(source: &Source) -> Vec<(&'static str, DynamicImage)> {
    let size = (source.texels.width, source.texels.height);
    (0..if source.has_alpha { 4 } else { 3 })
        .filter_map(|c| {
            let grey = GrayImage::from_raw(size.0, size.1, plane(&source.texels, c, size, false))?;
            Some((LETTERS[c], DynamicImage::ImageLuma8(grey)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(width: u32, height: u32, rgba: &[u8]) -> Source {
        Source {
            texels: Texels {
                width,
                height,
                rgba: rgba.to_vec(),
            },
            full_size: (width, height),
            has_alpha: true,
            deep: false,
        }
    }

    /// What the viewport shader computes.
    fn shown(view: ViewChannels, texel: [f32; 4]) -> [f32; 4] {
        let t = view.transform();
        std::array::from_fn(|i| (0..4).map(|j| t.rows[i][j] * texel[j]).sum::<f32>() + t.bias[i])
    }

    #[test]
    fn channels_show_alone_as_grey_and_combined_in_place() {
        let texel = [0.1, 0.2, 0.3, 0.4];
        let mut view = ViewChannels::default();
        assert_eq!(shown(view, texel), texel);
        view.solo(3);
        assert_eq!(shown(view, texel), [0.4, 0.4, 0.4, 1.0]);
        view.solo(1);
        assert_eq!(shown(view, texel), [0.2, 0.2, 0.2, 1.0]);
        view.toggle(0);
        assert_eq!(shown(view, texel), [0.1, 0.2, 0.0, 1.0]);
        view.toggle(0);
        view.toggle(1);
        assert_eq!(view.0, [false, true, false, false]);
    }

    #[test]
    fn a_pack_copies_values_unchanged_and_inverts_and_fills() {
        let a = source(2, 1, &[128, 7, 9, 200, 55, 8, 10, 201]);
        let slots = [
            slot(0, false, 0),
            slot(3, false, 0),
            slot(1, true, 0),
            slot(0, false, 77),
        ];
        let sources = [Some(&a), Some(&a), Some(&a), None];
        let size = pack_size(&sources).unwrap();
        // Copied bytes are the same whether the output is colour or data.
        for color in [false, true] {
            let packed = pack(&slots, &sources, size, color);
            assert_eq!(packed.rgba, [128, 200, 248, 77, 55, 201, 247, 77]);
        }
    }

    #[test]
    fn a_smaller_source_is_averaged_as_light_only_when_it_is_colour() {
        let stripes = source(2, 1, &[0, 0, 0, 0, 255, 255, 255, 255]);
        let slots = PRESETS[0].slots;
        let sources = [Some(&stripes); 4];
        let data = pack(&slots, &sources, (1, 1), false).rgba;
        assert!(data.iter().all(|v| (127..=128).contains(v)), "{data:?}");
        let color = pack(&slots, &sources, (1, 1), true).rgba;
        assert!(
            color[..3].iter().all(|v| (187..=188).contains(v)),
            "{color:?}"
        );
        assert!((127..=128).contains(&color[3]), "alpha is data: {color:?}");
    }

    #[test]
    fn the_largest_source_sets_the_size() {
        let small = source(1, 1, &[1, 2, 3, 4]);
        let large = source(2, 2, &[9; 16]);
        assert_eq!(
            pack_size(&[Some(&small), None, Some(&large), None]),
            Some((2, 2))
        );
        assert_eq!(pack_size(&[None; 4]), None);
    }

    #[test]
    fn a_split_keeps_each_channel_and_skips_a_missing_alpha() {
        let mut a = source(1, 1, &[10, 20, 30, 40]);
        let parts = split(&a);
        let values: Vec<_> = parts
            .iter()
            .map(|(letter, image)| (*letter, image.to_luma8().into_raw()))
            .collect();
        assert_eq!(
            values,
            [
                ("R", vec![10]),
                ("G", vec![20]),
                ("B", vec![30]),
                ("A", vec![40])
            ]
        );
        a.has_alpha = false;
        assert_eq!(split(&a).len(), 3);
    }
}
