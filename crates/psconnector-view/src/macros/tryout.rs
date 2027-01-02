//! Tries a macro's script against a recording of AI Chat (ADR 0007): the recording is the screen, and no press
//! reaches the PS5. At each press of the recording the screen waits for the script to press too. The first press
//! that differs ends the trial.
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use psconnector::Button;
use psconnector_protocol::{ButtonAction, Command};

use super::options::Values;
use super::parts::{self, Host};
use super::script::{PORT, Script};
use super::watch::Watched;

/// How long the screen waits for a press
const WAITS: Duration = Duration::from_secs(10);
/// Presses this close are at once, in any order
const AT_ONCE: f64 = 0.02;
/// After the end of the recording, for the script to see that it should stop
const ENDS: Duration = Duration::from_secs(3);
const LONGEST: Duration = Duration::from_secs(200);
/// Of what the script printed, the end
const LOG: usize = 4000;

/// How a trial went.
#[derive(Debug)]
pub(crate) struct Tried {
    pub(crate) passed: bool,
    pub(crate) says: String,
    /// The time in the recording where it ended
    pub(crate) at: f64,
    pub(crate) log: String,
}

struct Stage<'a> {
    watched: &'a Watched,
    /// Presses to come, and how many there were
    left: Vec<(f64, Button)>,
    all: usize,
    /// The time in the recording at a moment; it goes on from there by the clock
    from: (f64, Instant),
    /// It presses earlier than the recording, at most by this
    early: f64,
    failed: Option<(f64, String)>,
    /// Presses since it last looked at the screen, and the most there were in a row
    blind: usize,
    most_blind: usize,
    /// The picture shown last
    shown: Option<(usize, Vec<u8>)>,
}

impl<'a> Stage<'a> {
    fn new(watched: &'a Watched) -> Self {
        let mut left = watched.presses();
        // never pressed by a script here
        left.retain(|(_, b)| !matches!(b, Button::Ps | Button::Share));
        let from = (0.0, Instant::now());
        Self { watched, all: left.len(), left, from, early: 0.0, failed: None, blind: 0, most_blind: 0, shown: None }
    }

    /// Where the recording is, and for how long it has waited there.
    fn now(&self) -> (f64, Duration) {
        let at = self.from.0 + self.from.1.elapsed().as_secs_f64();
        let end = self.left.first().map_or(self.watched.seconds, |(t, _)| *t).max(self.from.0);
        (at.min(end), Duration::from_secs_f64((at - end).max(0.0)))
    }

    fn fail(&mut self, says: String) {
        let at = self.now().0;
        self.failed.get_or_insert((at, says));
    }

    fn pressed(&mut self, b: Button) {
        if self.failed.is_some() {
            return;
        }
        let (at, _) = self.now();
        let Some(next) = self.left.first().map(|(t, _)| *t) else {
            if at < self.watched.seconds {
                self.fail(format!(
                    "At {at:.1} s the script pressed {}, and the recording has no more presses.",
                    b.name()
                ));
            }
            return;
        };
        let found = self.left.iter().take_while(|(t, _)| *t <= next + AT_ONCE).position(|(_, other)| *other == b);
        if let Some(i) = found {
            self.early = self.early.max(next - at);
            self.from = (next, Instant::now());
            self.left.remove(i);
            self.blind += 1;
            self.most_blind = self.most_blind.max(self.blind);
        } else {
            let (want, n) = (self.left[0].1.name(), self.all - self.left.len() + 1);
            self.fail(format!(
                "Press {n} differs. At {at:.1} s the script pressed {}. The recording pressed {want} at {next:.1} s.",
                b.name()
            ));
        }
    }

    /// Whether the recording is at its end, or the trial is.
    fn ended(&mut self) -> bool {
        let (at, waited) = self.now();
        if let Some((_, want)) = self.left.first().filter(|_| waited > WAITS) {
            let n = self.all - self.left.len() + 1;
            let want = want.name();
            self.fail(format!(
                "The script pressed nothing for {} s where the recording pressed {want} at {at:.1} s, press {n} of {}.",
                WAITS.as_secs(),
                self.all
            ));
        }
        self.failed.is_some() || self.left.is_empty() && at >= self.watched.seconds
    }

    fn frame(&mut self, region: Option<[u32; 4]>) -> Result<Vec<u8>> {
        self.blind = 0;
        let (w, h) = (self.watched.width, self.watched.height);
        let n = self.watched.at(self.now().0);
        if self.shown.as_ref().is_none_or(|(i, _)| *i != n) {
            self.shown = Some((n, self.watched.rgb(n)?));
        }
        let rgb = &self.shown.as_ref().expect("just read").1;
        let region = region.unwrap_or([0, 0, 1280, 720]);
        let Some((w, h, rgb)) = crate::commands::part(w, h, rgb, region) else {
            return Ok(b"err nothing in that region\n".to_vec());
        };
        let mut reply = psconnector_protocol::image_header(w, h, rgb.len()).into_bytes();
        reply.extend(rgb);
        Ok(reply)
    }
}

/// Plays the window's part for the one script there is, until `over`.
fn window(listener: &TcpListener, stage: &Mutex<Stage>, over: &(dyn Fn() -> bool + Sync)) -> Result<()> {
    listener.set_nonblocking(true)?;
    let socket: TcpStream = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(_) if over() => return Ok(()),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    let mut to = socket.try_clone()?;
    for line in BufReader::new(socket).lines() {
        let Ok(line) = line else { break };
        let reply = match Command::parse_line(&line) {
            Ok(Command::Button { button, action }) => {
                if action != ButtonAction::Release {
                    stage.lock().unwrap().pressed(button);
                }
                if let ButtonAction::Tap { hold } = action {
                    std::thread::sleep(Duration::from_secs_f64(hold.clamp(0.0, 5.0)));
                }
                b"ok\n".to_vec()
            }
            Ok(Command::Frame { region }) => stage.lock().unwrap().frame(region)?,
            Ok(Command::ShouldStop) => {
                if stage.lock().unwrap().ended() {
                    b"ok yes\n".to_vec()
                } else {
                    b"ok no\n".to_vec()
                }
            }
            Ok(Command::Quality(_)) => {
                let s = stage.lock().unwrap();
                let about = serde_json::json!({
                    "quality": "720p", "width": s.watched.width, "height": s.watched.height, "reconnecting": false,
                });
                format!("ok {about}\n").into_bytes()
            }
            Ok(_) => b"ok\n".to_vec(),
            Err(e) => format!("err {e}\n").into_bytes(),
        };
        if to.write_all(&reply).is_err() {
            break;
        }
    }
    Ok(())
}

/// Tries the script in `folder` with `given` for its options. `stop` ends it at once.
pub(crate) fn run(folder: &Path, watched: &Watched, given: &Values, stop: &(dyn Fn() -> bool + Sync)) -> Result<Tried> {
    let script = Script::read(folder)?;
    let values = script.values(given)?;
    let host = Host { stop, say: &|line| log::info!("macro trial: {line}") };
    let vm = parts::machine(&script.needs, PORT, host)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let (mut log, started) = (Vec::new(), Instant::now());
    let stage = Mutex::new(Stage::new(watched));
    let ended = Mutex::new(None::<Instant>);
    let over = || {
        let mut stage = stage.lock().unwrap();
        if started.elapsed() > LONGEST {
            stage.fail("The trial took too long.".into());
        }
        let done = stage.ended();
        let mut ended = ended.lock().unwrap();
        let since = done.then(|| *ended.get_or_insert_with(Instant::now));
        stop() || stage.failed.is_some() || since.is_some_and(|t| t.elapsed() > ENDS)
    };
    let finished = AtomicBool::new(false);
    let gone = || finished.load(Ordering::Acquire) || over();
    let code = std::thread::scope(|scope| {
        let window = scope.spawn(|| window(&listener, &stage, &gone));
        let code = script.play(&vm, port, &values, None, &over, &mut log);
        finished.store(true, Ordering::Release);
        if let Ok(Err(e)) = window.join() {
            log::warn!("macro trial: {e:#}");
        }
        code
    });
    let _ = vm.stop();
    ensure!(!stop(), "stopped");
    let code = code?;
    let ended = ended.into_inner().unwrap_or_else(|e| e.into_inner()).is_some();
    let stage = stage.into_inner().unwrap_or_else(|e| e.into_inner());
    let did = stage.all - stage.left.len();
    let mut log = String::from_utf8_lossy(&log).into_owned();
    // the trial ended it there: that is no fault of the script
    if log.trim_end().ends_with("KeyboardInterrupt")
        && let Some(i) = log.rfind("Traceback (most recent call last):")
    {
        log.truncate(i);
    }
    let from = log.char_indices().rev().nth(LOG).map_or(0, |(i, _)| i);
    let early = if stage.early > 0.5 {
        format!(" It pressed up to {:.1} s earlier than the recording.", stage.early)
    } else {
        String::new()
    };
    let (at, _) = stage.now();
    let (passed, says, at) = match stage.failed {
        Some((at, says)) => (false, says, at),
        None if !stage.left.is_empty() => {
            (false, format!("The script ended with exit code {code} after {did} of {} presses.", stage.all), at)
        }
        // stopped from here it has whatever code Stop gives it
        None if code != 0 && !ended => {
            (false, format!("All {did} presses were the same, but the script ended with exit code {code}."), at)
        }
        // it would do the same whatever the screen shows
        None if did > 0 && stage.most_blind == did => (
            false,
            format!(
                "All {did} presses were the same, but the script made them without looking at the screen in between. Against its own recording that always fits, and says nothing about the next time. Read from the screen what to press, or when to go on."
            ),
            at,
        ),
        None => (
            true,
            format!(
                "All {did} presses were the same. {} of them in a row at most came without a look at the screen.",
                stage.most_blind
            ),
            at,
        ),
    };
    Ok(Tried { passed, says: says + &early, at, log: log[from..].to_owned() })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::path::PathBuf;

    const W: usize = 1280;
    pub(crate) const SIGNS: [&str; 4] = ["cross", "circle", "triangle", "square"];

    /// Draws a white disc with one of the four signs, as the carving game shows them.
    pub(crate) fn disc(rgb: &mut [u8], (cx, cy): (i32, i32), sign: &str) {
        for (x, y) in (-30..=30).flat_map(|y: i32| (-30..=30).map(move |x: i32| (x, y))) {
            let r2 = x * x + y * y;
            if r2 > 900 {
                continue;
            }
            let black = match sign {
                "cross" => x.abs().max(y.abs()) < 14 && ((x - y).abs() < 4 || (x + y).abs() < 4),
                "circle" => (100..196).contains(&r2),
                "square" => (10..14).contains(&x.abs().max(y.abs())),
                _ => {
                    let inside = |s: i32| y < 12 - s && y > 2 * x.abs() - 16 + 2 * s;
                    inside(0) && !inside(4)
                }
            };
            let at = ((cy + y) * W as i32 + cx + x) as usize * 3;
            rgb[at..at + 3].fill(if black { 20 } else { 245 });
        }
    }

    /// Two rounds of a carving, and the presses that go with them.
    fn carving(folder: PathBuf) -> Watched {
        let mut noise = 7u32;
        let mut empty = || -> Vec<u8> {
            let grain = |i: usize| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (40 + i / 3 % W / 12) as u8 + (noise >> 29) as u8
            };
            (0..W * 720 * 3).map(grain).collect()
        };
        let mut frames = vec![(0.0, empty())];
        let (mut events, mut t) = (Vec::new(), 1.0);
        for row in [["circle", "cross", "triangle", "square"], ["square", "square", "circle", "triangle"]] {
            // it appears one by one from the right, and is pressed when all are there
            for from in (0..4).rev() {
                let mut rgb = empty();
                for (i, sign) in row.iter().enumerate().skip(from) {
                    disc(&mut rgb, (520 + 80 * i as i32, 590), sign);
                }
                frames.push((t, rgb));
                t += 0.1;
            }
            t += 0.5;
            for sign in row {
                events.push(json!({"t": t, "b": sign, "a": "press"}));
                events.push(json!({"t": t + 0.05, "b": sign, "a": "release"}));
                t += 0.1;
            }
            frames.push((t, empty()));
            t += 0.6;
        }
        Watched::synthetic(folder, (W, 720), &frames, events)
    }

    fn write(folder: &Path, script: &str) {
        std::fs::write(folder.join("macro.json"), r#"{"script": "main.py", "by": "ai"}"#).unwrap();
        std::fs::write(folder.join("main.py"), script).unwrap();
    }

    const READS: &str = r#"
import time
from psconnector import PS
SLOTS = [(520 + 80 * i - 36, 590 - 36, 72, 72) for i in range(4)]
SIGNS = ('cross', 'circle', 'triangle', 'square')
def row(ps):
    out = []
    for slot in SLOTS:
        best = max(((ps.find(s + '.png', region=slot, at_least=0.5) or (0, 0, 0))[2], s) for s in SIGNS)
        out.append(best[1] if best[0] > 0.9 else None)
    return out
with PS() as ps:
    last = done = None
    while not ps.should_stop():
        now = row(ps)
        if not any(now):
            done = None
        elif all(now) and now == last and now != done:
            ps.store('row', ' '.join(now)); print('row', *now)
            ps.taps(*WHAT)
            done = now
        last = now
"#;

    /// A right script is told from one that presses in the wrong order and from one that does nothing.
    #[test]
    #[ignore = "starts a guest from a disk named for the test, and downloads to it the first time"]
    fn a_carving_is_read_and_a_wrong_script_stops_at_its_first_wrong_press() {
        parts::tests::test_disk();
        let root = std::env::temp_dir().join(format!("psconnector-tryout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (watched, folder) = (carving(root.join("watched")), root.join("macro"));
        std::fs::create_dir_all(&folder).unwrap();
        for sign in SIGNS {
            let mut rgb = vec![40; W * 720 * 3];
            disc(&mut rgb, (100, 100), sign);
            let (w, h, rgb) = crate::commands::part(W, 720, &rgb, [80, 80, 40, 40]).unwrap();
            std::fs::write(folder.join(format!("{sign}.png")), psconnector_protocol::png(w, h, &rgb, false).unwrap())
                .unwrap();
        }
        let go = |script: &str| {
            write(&folder, script);
            let started = Instant::now();
            let tried = run(&folder, &watched, &Values::new(), &|| false).unwrap();
            println!("{:.1} s: {tried:?}", started.elapsed().as_secs_f64());
            tried
        };
        let right = go(&READS.replace("WHAT", "now"));
        assert!(right.passed && right.log.contains("row square square circle triangle"), "{right:?}");
        assert!(!folder.join("data").exists(), "a trial leaves nothing");
        // right in the first round, then the other way round
        let wrong = go(&READS.replace("WHAT", "(now if now[0] == 'circle' else now[::-1])"));
        assert!(!wrong.passed && wrong.says.contains("Press 5 differs"), "{wrong:?}");
        assert!(!wrong.log.contains("Traceback"), "{wrong:?}");
        assert!(wrong.says.contains("the script pressed triangle. The recording pressed square"), "{wrong:?}");
        // the recording itself, which fits it always
        std::fs::write(folder.join("way.json"), watched.to_macro()).unwrap();
        let blind = go("from psconnector import PS\nwith PS() as ps: ps.play('way.json')");
        assert!(!blind.passed && blind.says.contains("without looking"), "{blind:?}");
        let lazy = go("import time; time.sleep(60)");
        assert!(!lazy.passed && lazy.says.contains("pressed nothing for 10 s"), "{lazy:?}");
        let broken = go("print('hello'); import nothing");
        assert!(
            !broken.passed && broken.says.contains("exit code 1") && broken.log.contains("No module"),
            "{broken:?}"
        );
        let started = Instant::now();
        assert!(
            run(&folder, &watched, &Values::new(), &|| started.elapsed() > Duration::from_secs(1)).is_err(),
            "stopped"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Any macro against any recording: their folders are named in PSCONNECTOR_TRY_MACRO and PSCONNECTOR_TRY_WATCHED.
    #[test]
    #[ignore = "tries a macro and a recording named for it"]
    fn a_macro_named_is_tried() {
        let folder = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
        let at = folder("PSCONNECTOR_TRY_WATCHED");
        let v: Value = serde_json::from_slice(&std::fs::read(at.join("watch.json")).unwrap()).unwrap();
        let watches = super::super::watch::Watches(at.parent().unwrap().into());
        let watched = watches.open(v["number"].as_u64().unwrap(), v["game"].as_str().unwrap()).unwrap();
        let chosen =
            std::env::var("PSCONNECTOR_TRY_VALUES").map(|v| serde_json::from_str(&v).unwrap()).unwrap_or_default();
        println!("{:#?}", run(&folder("PSCONNECTOR_TRY_MACRO"), &watched, &chosen, &|| false).unwrap());
    }

    fn short(presses: &[(f64, &str)]) -> Watched {
        let folder = std::env::temp_dir().join(format!("psconnector-stage-{}", std::process::id()));
        let mut w = Watched::synthetic(folder, (1, 1), &[(0.0, vec![0; 3])], Vec::new());
        w.events = presses.iter().map(|(t, b)| json!({"t": t, "b": b, "a": "press"})).collect();
        w.seconds = 0.3;
        w
    }

    #[test]
    fn the_recording_waits_for_each_press_and_takes_no_other() {
        let w = short(&[(0.05, "l1"), (0.06, "cross"), (0.2, "down")]);
        let mut s = Stage::new(&w);
        std::thread::sleep(Duration::from_millis(100));
        assert!(s.now().0 == 0.05 && !s.ended(), "it waits there");
        // at once: in any order
        s.pressed(Button::Cross);
        s.pressed(Button::L1);
        assert_eq!(s.left.len(), 1);
        // earlier than it was: goes on from there
        s.pressed(Button::Down);
        assert_eq!(s.most_blind, 3);
        assert!(s.failed.is_none() && s.early > 0.1 && s.now().0 >= 0.2);
        s.pressed(Button::Down);
        assert!(s.failed.as_ref().unwrap().1.contains("no more presses"));
        assert!(s.ended());

        let mut s = Stage::new(&w);
        s.pressed(Button::Down);
        assert!(s.failed.as_ref().unwrap().1.contains("Press 1 differs"), "{:?}", s.failed);
        std::fs::remove_dir_all(std::env::temp_dir().join(format!("psconnector-stage-{}", std::process::id())))
            .unwrap();
    }
}
