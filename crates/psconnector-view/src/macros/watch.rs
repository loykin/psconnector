//! Recordings AI Chat makes to write a macro by (ADR 0007): the screen, some pictures a second, and the presses made
//! meanwhile, by the AI or by the player showing how something is done. They are in the settings folder, two at most.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use psconnector::{Button, Frame};
use psconnector_protocol::{ButtonAction, Command};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::record::{self, Event, Recorder};

/// Between two pictures
const EVERY: Duration = Duration::from_millis(100);
/// Recordings there are at most, and how large one may be: a picture takes up to 1.5 MB, and a minute has 600
const KEPT: usize = 2;
const LARGEST: u64 = 1 << 30;
const ABOUT: &str = "watch.json";

/// One recording.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Watched {
    pub(crate) number: u64,
    /// Of one game, and not for another
    game: String,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) seconds: f64,
    /// When each picture was taken, in seconds from the start; each is a PNG by its place in the list
    pub(crate) pictures: Vec<f64>,
    /// As in a macro's recording
    pub(crate) events: Vec<Value>,
    #[serde(skip)]
    folder: PathBuf,
}

/// Takes the picture there is now.
pub(crate) type Camera = Arc<dyn Fn() -> Option<Arc<Frame>> + Send + Sync>;

/// Where they are.
#[derive(Clone)]
pub(crate) struct Watches(pub(crate) PathBuf);

impl Watches {
    pub(crate) fn usual() -> Self {
        Self(psconnector_protocol::settings::dir().join("watched"))
    }

    /// The numbers there are, lowest first.
    fn numbers(&self) -> Vec<u64> {
        let entries = std::fs::read_dir(&self.0).into_iter().flatten().flatten();
        let mut all: Vec<u64> = entries.filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
        all.sort_unstable();
        all
    }

    pub(crate) fn open(&self, number: u64, game: &str) -> Result<Watched> {
        let none = || format!("There is no recording {number} of this game. The last {KEPT} are kept.");
        let folder = self.0.join(number.to_string());
        let text = std::fs::read(folder.join(ABOUT)).with_context(none)?;
        let w: Watched = serde_json::from_slice(&text).with_context(none)?;
        ensure!(w.game == game && !w.pictures.is_empty(), none());
        Ok(Watched { folder, number, ..w })
    }

    /// The last one made of a game.
    pub(crate) fn newest(&self, game: &str) -> Result<Watched> {
        let found = self.numbers().into_iter().rev().find_map(|n| self.open(n, game).ok());
        found.context("There is no recording of this game. AI Chat makes one when it writes a macro.")
    }

    /// Records while `during` goes on, and keeps it if that ends well.
    pub(crate) fn record(
        &self,
        game: &str,
        camera: &Camera,
        recorder: &Recorder,
        during: impl FnOnce() -> Result<()>,
    ) -> Result<Watched> {
        // the oldest goes first, for the room
        let numbers = self.numbers();
        for old in numbers.iter().rev().skip(KEPT - 1) {
            std::fs::remove_dir_all(self.0.join(old.to_string()))?;
        }
        let number = numbers.last().map_or(1, |n| n + 1);
        let folder = self.0.join(number.to_string());
        std::fs::create_dir_all(&self.0)?;
        std::fs::create_dir(&folder).context("cannot keep a recording")?;
        let done = AtomicBool::new(false);
        recorder.watch();
        let start = Instant::now();
        let made = std::thread::scope(|scope| {
            let taking = scope.spawn(|| {
                let (mut times, mut size, mut last, mut bytes) = (Vec::new(), (0, 0), None, 0u64);
                while !done.load(Ordering::Acquire) {
                    let at = start.elapsed();
                    if let Some(f) = camera().filter(|f| last.as_ref().is_none_or(|l| !Arc::ptr_eq(l, f))) {
                        if size == (0, 0) {
                            size = (f.width.min(1280), f.height.min(720));
                        }
                        let png = picture(&f, size)?;
                        bytes += png.len() as u64;
                        ensure!(bytes <= LARGEST, "The recording got too large. Record a shorter time.");
                        std::fs::write(folder.join(format!("{:04}.png", times.len())), png)?;
                        times.push((at.as_secs_f64() * 1000.0).round() / 1000.0);
                        last = Some(f);
                    }
                    std::thread::sleep((at + EVERY).saturating_sub(start.elapsed()));
                }
                Ok((times, size))
            });
            let went = std::panic::catch_unwind(std::panic::AssertUnwindSafe(during));
            done.store(true, Ordering::Release);
            let (seconds, events) = (start.elapsed().as_secs_f64(), recorder.watched().map(|t| t.into_events()));
            let taken = taking.join().map_err(|_| anyhow::anyhow!("The recording broke."))?;
            went.map_err(|_| anyhow::anyhow!("The recording broke."))??;
            let (pictures, (width, height)) = taken?;
            ensure!(!pictures.is_empty(), "There was no picture to record.");
            let w = Watched {
                number,
                game: game.into(),
                width,
                height,
                seconds,
                pictures,
                events: events.unwrap_or_default(),
                folder: folder.clone(),
            };
            std::fs::write(folder.join(ABOUT), serde_json::to_vec(&w)?)?;
            Ok(w)
        });
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&folder);
        }
        made
    }
}

/// Without the two lowest bits, which are noise and half of the file.
fn picture(f: &Frame, (w, h): (usize, usize)) -> Result<Vec<u8>> {
    let mut rgb = record::downscale(f, record::FULL, (w, h));
    rgb.iter_mut().for_each(|v| *v = v.saturating_add(2) & !3);
    Ok(psconnector_protocol::png(w, h, &rgb, false)?)
}

impl Watched {
    /// The picture that was there at a time: its place in the list.
    pub(crate) fn at(&self, seconds: f64) -> usize {
        self.pictures.partition_point(|t| *t <= seconds).saturating_sub(1)
    }

    pub(crate) fn rgb(&self, picture: usize) -> Result<Vec<u8>> {
        let (w, h, rgb) = record::read_png(&self.folder.join(format!("{picture:04}.png")))?;
        ensure!((w, h) == (self.width, self.height), "The recording is broken.");
        Ok(rgb)
    }

    /// The buttons pressed, each with its time.
    pub(crate) fn presses(&self) -> Vec<(f64, Button)> {
        let pressed = self.events.iter().filter_map(record::read_event).filter_map(|(t, e)| match e {
            Event::Input(Command::Button { button, action: ButtonAction::Press }) => Some((t, button)),
            _ => None,
        });
        pressed.collect()
    }

    /// As the recording of a macro, which `ps.play` plays.
    pub(crate) fn to_macro(&self) -> Vec<u8> {
        let v = serde_json::json!({
            "version": 1, "duration": self.seconds, "events": self.events, "checkpoints": [],
        });
        format!("{v:#}\n").into_bytes()
    }

    #[cfg(test)]
    pub(crate) fn synthetic(
        folder: PathBuf,
        size: (usize, usize),
        frames: &[(f64, Vec<u8>)],
        events: Vec<Value>,
    ) -> Self {
        std::fs::create_dir_all(&folder).unwrap();
        for (i, (_, rgb)) in frames.iter().enumerate() {
            let png = psconnector_protocol::png(size.0, size.1, rgb, false).unwrap();
            std::fs::write(folder.join(format!("{i:04}.png")), png).unwrap();
        }
        let pictures: Vec<f64> = frames.iter().map(|(t, _)| *t).collect();
        let seconds = pictures.last().unwrap() + 1.0;
        Self { number: 1, game: "sample".into(), width: size.0, height: size.1, seconds, pictures, events, folder }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU8;

    #[test]
    fn the_screen_and_the_presses_are_recorded_together() {
        let root = std::env::temp_dir().join(format!("psconnector-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (watches, recorder) = (Watches(root.clone()), Recorder::default());
        let shade = Arc::new(AtomicU8::new(0));
        let now = shade.clone();
        let camera: Camera = Arc::new(move || {
            let rgb = vec![now.load(Ordering::SeqCst); 64 * 36 * 3];
            Some(Arc::new(Frame::new(64, 36, psconnector::PixelFormat::Rgb8, rgb, 0)))
        });
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        let w = watches
            .record("a", &camera, &recorder, || {
                wait(250);
                recorder.sent_button(Button::Cross, true);
                shade.store(200, Ordering::SeqCst);
                wait(20);
                recorder.sent_button(Button::Cross, false);
                // the player's own pad is in it too
                recorder.button(Button::Up, true);
                wait(250);
                Ok(())
            })
            .unwrap();
        assert_eq!(recorder.moves(), 1, "what the AI presses is not the player's move");
        let w = watches.open(w.number, "a").unwrap();
        let presses = w.presses();
        assert_eq!(presses.iter().map(|p| p.1).collect::<Vec<_>>(), [Button::Cross, Button::Up]);
        assert_eq!(w.events.last().unwrap()["a"], "release", "nothing stays held");
        assert_eq!(w.rgb(w.at(presses[0].0)).unwrap()[0], 0, "the screen from before the press");
        assert_eq!(w.rgb(w.at(99.0)).unwrap()[0], 200);
        assert!(watches.open(w.number, "b").is_err(), "another game's");
        // one that fails leaves nothing, and only the last ones stay
        assert!(watches.record("a", &camera, &recorder, || anyhow::bail!("stopped")).is_err());
        assert!(recorder.watched().is_none());
        for _ in 0..3 {
            watches
                .record("a", &camera, &recorder, || {
                    wait(20);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(watches.numbers().len(), KEPT);
        assert!(watches.open(1, "a").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A moving game at 1080p, whose pictures no codec makes small.
    #[test]
    #[ignore = "a measurement, for a release build"]
    fn a_moving_picture_is_recorded_ten_times_a_second() {
        let root = std::env::temp_dir().join(format!("psconnector-watch-speed-{}", std::process::id()));
        let noise = |n: u32| {
            let grain = |i: u32| (i / 5760 % 200) as u8 + ((i ^ n).wrapping_mul(2_654_435_761) >> 28) as u8;
            Arc::new(Frame::new(
                1920,
                1080,
                psconnector::PixelFormat::Rgb8,
                (0..1920 * 1080 * 3).map(grain).collect(),
                0,
            ))
        };
        let (frames, n) = ([noise(1), noise(7)], std::sync::atomic::AtomicUsize::new(0));
        let camera: Camera = Arc::new(move || Some(frames[n.fetch_add(1, Ordering::SeqCst) % 2].clone()));
        let w = Watches(root.clone()).record("a", &camera, &Recorder::default(), || {
            std::thread::sleep(Duration::from_secs(5));
            Ok(())
        });
        let w = w.unwrap();
        let bytes: u64 = std::fs::read_dir(&w.folder).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
        println!(
            "{} pictures in {:.1} s, {} KB each",
            w.pictures.len(),
            w.seconds,
            bytes / 1000 / w.pictures.len() as u64
        );
        std::fs::remove_dir_all(root).unwrap();
        assert!(w.pictures.len() >= 45);
    }
}
