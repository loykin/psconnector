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
    // HDR passed through: 10-bit YUV as sent; otherwise BGRA, with VideoToolbox mapping HDR to the display
    let passthrough = hdr && passthrough;
    use super::vt::{HevcError, VtHevc};

    std::thread::Builder::new()
        .name("psconnector-hevc".into())
        .spawn(move || {
            let mut decoder = VtHevc::new(passthrough);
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
                        let format = match (hdr, passthrough) {
                            (true, true) => PixelFormat::Hdr10,
                            (true, false) => PixelFormat::BgraHdr8,
                            _ => PixelFormat::Bgra8,
                        };
                        if !announced {
                            log::info!(
                                "HEVC decoded by VideoToolbox: {}x{} ({})",
                                width,
                                height,
                                match format {
                                    PixelFormat::Hdr10 => "HDR10 passed through as 10-bit YUV",
                                    PixelFormat::BgraHdr8 => "BGRA, HDR mapped to SDR display",
                                    _ => "BGRA, SDR",
                                }
                            );
                            announced = true;
                        }
                        out.send_replace(Some(Arc::new(Frame::native(super::hw::NativeBuf::new(pb), format, index))));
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
