//! H.265 decoding (VideoToolbox, macOS hardware). Other platforms get `hw`'s stand-in instead.

#[allow(unused_imports)]
use super::*;

pub(crate) fn spawn_hevc_decoder(
    rx: std::sync::mpsc::Receiver<(u16, std::time::Instant, Vec<u8>)>,
    out: watch::Sender<Option<Arc<Frame>>>,
    need_key: Arc<std::sync::atomic::AtomicBool>,
    hdr: bool,
    passthrough: bool,
) -> std::thread::JoinHandle<()> {
    // the output as `video::path` says: 8-bit YUV for SDR (what AI upscaling takes), BGRA mapped to SDR or
    // 10-bit as sent for HDR
    use super::vt::{HevcError, HevcOut, VtHevc};
    let codec = if hdr { crate::VideoCodec::H265Hdr } else { crate::VideoCodec::H265 };
    let kind = match crate::video::decode_path(codec, 0, 0, passthrough).decoded {
        crate::video::Decoded::Yuv8 => HevcOut::Yuv8,
        crate::video::Decoded::SdrFromHdr => HevcOut::Bgra,
        crate::video::Decoded::Hdr10 => HevcOut::Yuv10,
    };

    std::thread::Builder::new()
        .name("psconnector-hevc".into())
        .spawn(move || {
            let mut decoder = VtHevc::new(kind);
            let mut super_res = crate::video::super_res::SuperRes::default();
            let mut stats = DecodeStats::default();
            let mut next = rx.recv().ok();
            let mut announced = false;
            while let Some((index, queued_at, access_unit)) = next.take() {
                let queued = queued_at.elapsed();
                let t0 = std::time::Instant::now();
                let decoded = decoder.decode(&access_unit);
                let t_decode = t0.elapsed();
                let waiting = rx.try_recv();
                let behind = waiting.is_ok();
                match decoded {
                    Ok(pb) if !behind => {
                        let t1 = std::time::Instant::now();
                        let (width, height) = (pb.width(), pb.height());
                        // hand the decoder's buffer over as it is: the window maps HDR to its display on the GPU
                        let format = match kind {
                            HevcOut::Yuv10 => PixelFormat::Hdr10,
                            HevcOut::Bgra => PixelFormat::BgraHdr8,
                            // the PS5's SDR streams are BT.709; asked for video range, so it is
                            HevcOut::Yuv8 => PixelFormat::Nv12 { full_range: false, bt709: true },
                        };
                        if !announced {
                            log::info!(
                                "HEVC decoded by VideoToolbox: {}x{} ({})",
                                width,
                                height,
                                match format {
                                    PixelFormat::Hdr10 => "HDR10 passed through as 10-bit YUV",
                                    PixelFormat::BgraHdr8 => "BGRA, HDR mapped to SDR display",
                                    _ => "8-bit 4:2:0, SDR",
                                }
                            );
                            announced = true;
                        }
                        let mut buf = super::hw::NativeBuf::new(pb);
                        if kind == HevcOut::Yuv8 {
                            buf = super_res.apply(buf, false);
                        }
                        out.send_replace(Some(Arc::new(Frame::native(buf, format, index))));
                        stats.shown += 1;
                        stats.convert += t1.elapsed();
                    }
                    Ok(_) => stats.skipped += u32::from(behind),
                    Err(HevcError::MissingKeyframe) => {
                        need_key.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    Err(HevcError::Frame(e)) => {
                        warn!("HEVC decode failed: {e}");
                        decoder.reset();
                        need_key.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
                stats.decoded += 1;
                stats.queue += queued;
                stats.max_queue = stats.max_queue.max(queued);
                stats.decode += t_decode;
                stats.report();
                next = match waiting {
                    Ok(f) => Some(f),
                    Err(std::sync::mpsc::TryRecvError::Empty) => rx.recv().ok(),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
                };
            }
        })
        .expect("HEVC video thread")
}
