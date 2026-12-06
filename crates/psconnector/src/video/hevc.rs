//! H.265 decoding (SDR and HDR) on the platform's hardware decoder (`hw::HwHevc`); the console is not asked
//! for H.265 where there is none.

use super::hw::{H265, HevcError, Picture};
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
    let codec = if hdr { crate::VideoCodec::H265Hdr } else { crate::VideoCodec::H265 };
    let decoded = decode_path(codec, 0, 0, passthrough).decoded;
    let format = match decoded {
        Decoded::Hdr10 => PixelFormat::Hdr10,
        Decoded::SdrFromHdr => PixelFormat::BgraHdr8,
        // the PS5's SDR streams are BT.709; asked for video range, so it is
        Decoded::Yuv8 => PixelFormat::Nv12 { full_range: false, bt709: true },
    };

    std::thread::Builder::new()
        .name("psconnector-hevc".into())
        .spawn(move || {
            let Some(mut decoder) = hw::HwHevc::new(decoded) else {
                warn!("H.265 decoding is not available on this platform");
                return;
            };
            let mut super_res = super::super_res::SuperRes::default();
            let mut stats = DecodeStats::default();
            let mut next = rx.recv().ok();
            let mut announced = false;
            while let Some((index, queued_at, access_unit)) = next.take() {
                let queued = queued_at.elapsed();
                let t0 = std::time::Instant::now();
                let result = decoder.decode(&access_unit);
                let t_decode = t0.elapsed();
                let waiting = rx.try_recv();
                let behind = waiting.is_ok();
                match result {
                    Ok(buf) if !behind => {
                        let t1 = std::time::Instant::now();
                        if !announced {
                            log::info!(
                                "HEVC decoded by {}: {}x{} ({})",
                                hw::HwHevc::NAME,
                                buf.width(),
                                buf.height(),
                                match decoded {
                                    Decoded::Hdr10 => "HDR10 passed through as 10-bit YUV",
                                    Decoded::SdrFromHdr => "BGRA, HDR mapped to SDR display",
                                    Decoded::Yuv8 => "8-bit 4:2:0, SDR",
                                }
                            );
                            announced = true;
                        }
                        // handed over as it is: the window maps HDR to its display on the GPU
                        // (not bound to a variable first: unreachable without native buffers, which would warn)
                        out.send_replace(Some(Arc::new(Frame::native(
                            if decoded == Decoded::Yuv8 { super_res.apply(buf, false) } else { buf },
                            format,
                            index,
                        ))));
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
