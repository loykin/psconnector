//! One Media Foundation decoder on the GPU: coded pictures in, decoded ones out, still on the GPU.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_P010};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{Error, GUID, Interface, Result};

use super::gpu::Gpu;
use super::mf::Mf;
use super::picture::{NativeBuf, Pictures};

/// 1/60 s in Media Foundation's unit (100 ns)
const FRAME_TIME: i64 = 166_667;

/// A codec as Media Foundation and Direct3D name it.
pub(super) struct Codec {
    pub(super) subtype: GUID,
    /// What the GPU must support
    pub(super) profile: GUID,
    /// How the pictures come out, as Media Foundation and Direct3D name it
    output: GUID,
    pub(super) format: DXGI_FORMAT,
}

impl Codec {
    pub(super) fn ten_bit(&self) -> bool {
        self.format == DXGI_FORMAT_P010
    }
}

pub(super) const H264: Codec = Codec {
    subtype: MFVideoFormat_H264,
    profile: D3D11_DECODER_PROFILE_H264_VLD_NOFGT,
    output: MFVideoFormat_NV12,
    format: DXGI_FORMAT_NV12,
};
pub(super) const H265: Codec = Codec {
    subtype: MFVideoFormat_HEVC,
    profile: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
    output: MFVideoFormat_NV12,
    format: DXGI_FORMAT_NV12,
};
/// 10-bit, as HDR10 is
pub(super) const H265_10BIT: Codec = Codec {
    subtype: MFVideoFormat_HEVC,
    profile: D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10,
    output: MFVideoFormat_P010,
    format: DXGI_FORMAT_P010,
};

/// A decoded picture in a texture of the decoder's.
pub(super) struct Decoded {
    sample: IMFSample,
    /// The console's index of the frame it was coded in
    pub(super) index: u16,
}

pub(super) struct Transform {
    codec: &'static Codec,
    mf: &'static Mf,
    decoder: IMFTransform,
    pictures: Pictures,
    /// Keeps the device for the decoder
    _manager: IMFDXGIDeviceManager,
    /// The part of a decoded picture that is shown (the coded size is a multiple of 16)
    shown: (usize, usize),
    /// Time of the next unit. The console's index wraps, so it cannot be the timeline.
    next_time: i64,
    /// Units handed in whose picture has not come out: time and console index
    inside: VecDeque<(i64, u16)>,
    late_logged: bool,
}

impl Transform {
    /// Fails where the GPU or Windows cannot decode `codec`.
    pub(super) fn new(codec: &'static Codec) -> Result<Self> {
        let mf = Mf::get().ok_or_else(|| Error::from(MF_E_PLATFORM_NOT_INITIALIZED))?;
        // without this check a decoder would quietly work in software
        let gpu = Gpu::decoding(codec)?;
        // SAFETY: plain calls on objects made here
        unsafe {
            // already initialised (either way) is fine: the decoders work in both
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let decoder = mf.decoder(codec.subtype)?;
            let attributes = decoder.GetAttributes()?;
            if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                return Err(Error::new(MF_E_UNSUPPORTED_D3D_TYPE, "the decoder does not use the GPU"));
            }
            // each picture comes out as soon as it is decoded instead of after a few more
            attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let (manager, token) = mf.device_manager()?;
            manager.ResetDevice(&gpu.device, token)?;
            decoder.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let input = mf.media_type()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &codec.subtype)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            // a first guess: the decoder reads the size from the stream and says when it differs
            input.SetUINT64(&MF_MT_FRAME_SIZE, 1920 << 32 | 1080)?;
            if codec.ten_bit() {
                // without it the decoder offers 8-bit pictures only
                input.SetUINT32(&MF_MT_VIDEO_PROFILE, eAVEncH265VProfile_Main_420_10.0 as u32)?;
            }
            decoder.SetInputType(0, &input, 0)?;
            let mut made = Self {
                codec,
                mf,
                decoder,
                pictures: Pictures::new(&gpu, codec.format)?,
                _manager: manager,
                shown: (0, 0),
                next_time: 0,
                inside: VecDeque::new(),
                late_logged: false,
            };
            made.choose_output()?;
            made.decoder.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            made.decoder.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(made)
        }
    }

    /// Asks for pictures in the codec's format and in the size the stream has now.
    fn choose_output(&mut self) -> Result<()> {
        // SAFETY: plain calls; the blob is read into a buffer of the size it has
        unsafe {
            for i in 0.. {
                // ends the list with an error
                let output = self.decoder.GetOutputAvailableType(0, i)?;
                if output.GetGUID(&MF_MT_SUBTYPE)? != self.codec.output {
                    continue;
                }
                self.decoder.SetOutputType(0, &output, 0)?;
                let info = self.decoder.GetOutputStreamInfo(0)?;
                let gives = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
                if info.dwFlags & gives as u32 == 0 {
                    return Err(Error::new(MF_E_UNSUPPORTED_D3D_TYPE, "the decoder does not use the GPU"));
                }
                let size = output.GetUINT64(&MF_MT_FRAME_SIZE)?;
                self.shown = ((size >> 32) as usize, size as u32 as usize);
                // MFVideoArea: two offsets of 4 bytes, then the width and height that are shown
                let mut area = [0u8; 16];
                if output.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None).is_ok() {
                    let at = |i: usize| u32::from_le_bytes([area[i], area[i + 1], area[i + 2], area[i + 3]]) as usize;
                    if (1..=self.shown.0).contains(&at(8)) && (1..=self.shown.1).contains(&at(12)) {
                        self.shown = (at(8), at(12));
                    }
                }
                return Ok(());
            }
        }
        Err(MF_E_NO_MORE_TYPES.into())
    }

    /// Hands in one coded picture (Annex B) and takes out the newest decoded one, if there is one.
    pub(super) fn decode(&mut self, unit: &[u8], index: u16) -> Result<Option<Decoded>> {
        let time = self.next_time;
        self.next_time += FRAME_TIME;
        let sample = self.mf.sample(unit, time)?;
        let mut newest = None;
        // SAFETY: the sample lives through the call
        match unsafe { self.decoder.ProcessInput(0, &sample, 0) } {
            Err(e) if e.code() == MF_E_NOTACCEPTING => {
                newest = self.take_outputs()?;
                // SAFETY: as above
                unsafe { self.decoder.ProcessInput(0, &sample, 0) }?;
            }
            r => r?,
        }
        self.inside.push_back((time, index));
        let newest = self.take_outputs()?.or(newest);
        if let Some(d) = &newest
            && d.index != index
            && !self.late_logged
        {
            log::warn!("the video decoder gives pictures late ({} frames)", self.inside.len());
            self.late_logged = true;
        }
        Ok(newest)
    }

    /// Takes out every picture that is ready and keeps the newest.
    fn take_outputs(&mut self) -> Result<Option<Decoded>> {
        let mut newest = None;
        loop {
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            // SAFETY: the decoder makes the samples (checked in `choose_output`)
            let result = unsafe { self.decoder.ProcessOutput(0, &mut out, &mut status) };
            let [out] = out;
            let (sample, _events) = (ManuallyDrop::into_inner(out.pSample), ManuallyDrop::into_inner(out.pEvents));
            match result {
                Ok(()) => {
                    let Some(sample) = sample else { continue };
                    // SAFETY: a plain call
                    let time = unsafe { sample.GetSampleTime() }?;
                    // a picture whose time is not one handed in and still inside is not a new picture
                    let Some(at) = self.inside.iter().position(|(t, _)| *t == time) else { continue };
                    let index = self.inside[at].1;
                    self.inside.drain(..=at);
                    newest = Some(Decoded { sample, index });
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(newest),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.choose_output()?,
                Err(e) => return Err(e),
            }
        }
    }

    /// Copies a picture to a texture of its own, which the window can open.
    pub(super) fn keep(&mut self, picture: &Decoded) -> Result<NativeBuf> {
        // SAFETY: the buffer gives a texture, as it is asked for one
        unsafe {
            let buffer: IMFDXGIBuffer = picture.sample.GetBufferByIndex(0)?.cast()?;
            let mut texture = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut texture)?;
            let texture = ID3D11Texture2D::from_raw(texture);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            if desc.Format != self.codec.format {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let shown = (self.shown.0.min(desc.Width as usize), self.shown.1.min(desc.Height as usize));
            self.pictures.copy(&texture, buffer.GetSubresourceIndex()?, shown)
        }
    }
}
