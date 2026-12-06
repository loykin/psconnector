//! The frame texture: what the picture pass hands to the stages after it (window upscaling, present). Its
//! texture format says which light it holds, so a stage reads that from the texture it is given and nothing
//! else needs to tell it.

use eframe::wgpu;

/// The light a frame texture holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Light {
    /// SDR: 8-bit sRGB (`Rgba8UnormSrgb`), so filters blend in linear light; also readable through an
    /// `Rgba8Unorm` view as the encoded values, which is how the upscalers read and write it.
    Sdr,
    /// HDR10 as sent, in linear light: 16-bit float, 1.0 = SDR white, above it for highlights. The present
    /// pass fits it under the display's headroom.
    Hdr,
}

impl Light {
    /// The frame texture's format.
    pub(crate) const fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::Sdr => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Hdr => wgpu::TextureFormat::Rgba16Float,
        }
    }

    /// Other views of the frame texture that the stages after the picture pass use.
    pub(crate) const fn view_formats(self) -> &'static [wgpu::TextureFormat] {
        match self {
            Self::Sdr => &[wgpu::TextureFormat::Rgba8Unorm],
            Self::Hdr => &[],
        }
    }

    /// The light of a frame texture (or of a result made like one).
    pub(crate) fn of(texture: &wgpu::Texture) -> Self {
        if texture.format() == Self::Hdr.format() { Self::Hdr } else { Self::Sdr }
    }
}
