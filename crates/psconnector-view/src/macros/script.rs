//! Runs a macro's script in Pocketbox: `psconnector-view --script FOLDER` (ADR 0007).
//!
//! It is an ordinary macro process, as a replay is: the bar starts it, and time limits, rest mode, schedules and ■ Stop
//! work as for any macro. The guest has the macro's files and no way to this computer or the network. It listens, this
//! process dials it, and passes on to the command port what [`passes`] lets through.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use pocketbox::Machine;
use psconnector::Button;
use psconnector_protocol::Command;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::options::{self, Opt, Values};
use super::parts::{self, Host, Part};
use super::record;
use crate::platform::process::{catch_interrupt, interrupted};

/// Where the helper listens in the guest
pub(super) const PORT: u16 = 9876;
/// The same helper as for macros outside
const HELPER: &str = include_str!("../../../../python/psconnector.py");
/// Files of a macro's folder that go into the guest
const FILES: usize = 2000;
const BYTES: u64 = 64 << 20;
/// The folder of a macro for what its script keeps, and how much that may be
pub(super) const DATA: &str = "data";
const KEPT: u64 = 50 << 20;
/// Under it: screens to look at, of the last run
const SCREENS: &str = "screens";
const SCREENS_KEPT: usize = 20;
/// A command is a short line
const LINE: u64 = 64 << 10;
/// From Stop to the end of the script; the window ends this process after 3 s
const ENDS: Duration = Duration::from_millis(1500);

/// With `approved`, only the script with that digest.
pub(crate) fn run(folder: &Path, approved: Option<&str>) -> ! {
    catch_interrupt();
    let result = play(folder, approved, psconnector_protocol::port_from_env());
    std::process::exit(match result {
        _ if interrupted() => {
            println!("stopped");
            0
        }
        Ok(code) => code,
        Err(e) => {
            println!("{e:#}");
            2
        }
    })
}

fn play(folder: &Path, approved: Option<&str>, port: u16) -> Result<i32> {
    let script = Script::read(folder)?;
    // what was read here is what goes into the guest
    ensure!(approved.is_none_or(|d| d == script.digest()), "the macro changed after you approved it: it was not run");
    let given = std::env::var(options::ENV).ok().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let values = script.values(&given)?;
    let host = Host { stop: &interrupted, say: &|line| println!("{line}") };
    let vm = parts::machine(&script.needs, PORT, host)?;
    let code = script.play(&vm, port, &values, Some(folder), host.stop, &mut std::io::stdout());
    vm.stop()?;
    code
}

/// What goes into the guest.
pub(super) struct Script {
    main: String,
    pub(super) needs: Vec<&'static Part>,
    env: Vec<(String, String)>,
    options: Vec<Opt>,
    files: Vec<(String, Vec<u8>)>,
}

impl Script {
    pub(super) fn read(folder: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(folder.join(super::MACRO_FILE)).context(super::MACRO_FILE)?;
        let v: Value = serde_json::from_str(&text).context(super::MACRO_FILE)?;
        let def = super::macro_def(&v, Some("macro"), Some(&folder.to_path_buf())).map_err(|e| anyhow!(e))?;
        ensure!(def.script.is_some(), "this macro has no script");
        let needs = match &v["needs"] {
            Value::Null => Vec::new(),
            n => serde_json::from_value(n.clone()).context("\"needs\" is a list of names")?,
        };
        let mut files = Vec::new();
        collect(folder, "", &mut files, &mut 0)?;
        let main = v["script"].as_str().unwrap_or_default().to_owned();
        ensure!(files.iter().any(|(name, _)| *name == main), "{main} is not in the macro's folder");
        // in the place of a copy the macro may have: that one dials out
        files.retain(|(name, _)| name != "psconnector.py");
        files.push(("psconnector.py".into(), HELPER.into()));
        Ok(Self { main, needs: parts::named(&needs)?, env: def.env, options: def.options, files })
    }

    /// Its own values with those `given` in their place.
    pub(super) fn values(&self, given: &Values) -> Result<Values> {
        options::with(&self.options, &options::defaults(&self.options), given).map_err(|e| anyhow!(e))
    }

    /// Its source.
    pub(super) fn source(&self) -> String {
        let main = self.files.iter().find(|(name, _)| *name == self.main);
        main.map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default()
    }

    /// Tells it from any other, by all its files but those it stored itself.
    pub(super) fn digest(&self) -> String {
        let mut files: Vec<_> = self.files.iter().filter(|(name, _)| !name.starts_with("data/")).collect();
        files.sort_unstable();
        let mut all = Sha256::new();
        for (name, bytes) in files {
            for part in [name.as_bytes(), bytes] {
                all.update((part.len() as u64).to_le_bytes());
                all.update(part);
            }
        }
        all.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Runs it to its end, or until `stop`. What it prints goes to `log`, what it keeps to the macro's folder `keeps`.
    pub(super) fn play(
        &self,
        vm: &Machine,
        port: u16,
        values: &Values,
        keeps: Option<&Path>,
        stop: &(dyn Fn() -> bool + Sync),
        log: &mut (impl Write + Send),
    ) -> Result<i32> {
        let out =
            vm.command(["python3", "-c", UNPACK]).input(self.packed()).timeout(Duration::from_secs(30)).output()?;
        ensure!(out.code == 0, "the macro's files do not fit into Pocketbox: {}", out.errors());
        let languages: Vec<_> = self.needs.iter().filter_map(|p| p.language).collect();
        let mut command = vm
            .command(["sh", "-c", "cd macro && exec python3 -u \"$1\"", "macro", &self.main])
            .env("PSCONNECTOR_GUEST_PORT", PORT.to_string())
            .env("PSCONNECTOR_LANGUAGES", languages.join("+"))
            // with several threads it takes longer
            .env("OMP_THREAD_LIMIT", "1");
        for (k, v) in &self.env {
            command = command.env(k, v);
        }
        command = command.env(options::ENV, Value::Object(values.clone()).to_string());
        let process = command.spawn()?;
        let (line, log) = (Line::default(), Mutex::new(log));
        let say = |read: &dyn Fn(&mut [u8]) -> usize| {
            let mut buf = [0; 4096];
            loop {
                match read(&mut buf) {
                    0 => break,
                    n => {
                        let mut log = log.lock().unwrap();
                        let _ = log.write_all(&buf[..n]).and_then(|()| log.flush());
                    }
                }
            }
        };
        std::thread::scope(|scope| {
            let said = [scope.spawn(|| say(&|b| process.read(b))), scope.spawn(|| say(&|b| process.read_errors(b)))];
            let passing = scope.spawn(|| line.serve(vm, port, Data { folder: keeps.map(Into::into), screens: 0 }));
            let mut stopping = false;
            let out = loop {
                match process.wait_timeout(Duration::from_millis(50)) {
                    Ok(None) => {}
                    ended => break ended,
                }
                if !stopping && (stop() || passing.is_finished()) {
                    stopping = true;
                    process.stop(ENDS);
                }
            };
            line.end();
            said.into_iter().for_each(|t| drop(t.join()));
            let passed = passing.join().map_err(|_| anyhow!("the connection to the macro broke"))?;
            let out = out?.context("the script did not end")?;
            // what the two above had not read yet
            log.lock().unwrap().write_all(&[out.stdout, out.stderr].concat())?;
            passed?;
            Ok(out.code)
        })
    }

    /// The files in one piece: the length of the list, the list of names and sizes, and what is in them.
    fn packed(&self) -> Vec<u8> {
        let list: Vec<_> = self.files.iter().map(|(name, bytes)| (name, bytes.len())).collect();
        let list = serde_json::to_vec(&list).expect("names and numbers");
        let mut all = format!("{}\n", list.len()).into_bytes();
        all.extend(list);
        self.files.iter().for_each(|(_, bytes)| all.extend(bytes));
        all
    }
}

const UNPACK: &str = r#"
import json, os, sys
r = sys.stdin.buffer
for name, size in json.loads(r.read(int(r.readline()))):
    path = os.path.join('macro', name)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'wb') as f:
        f.write(r.read(size))
"#;

/// The files of a macro's folder. Links are left out, as they may lead anywhere, and so is what is hidden.
fn collect(folder: &Path, under: &str, files: &mut Vec<(String, Vec<u8>)>, bytes: &mut u64) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let (kind, name) = (entry.file_type()?, entry.file_name());
        let Some(name) = name.to_str().filter(|n| !n.starts_with('.') && *n != "__pycache__") else { continue };
        let name = format!("{under}{name}");
        if name == format!("{DATA}/{SCREENS}") {
            continue;
        }
        if kind.is_dir() {
            collect(&entry.path(), &format!("{name}/"), files, bytes)?;
        } else if kind.is_file() {
            // what it kept has its own limit when it is written
            *bytes += if name.starts_with("data/") { 0 } else { entry.metadata()?.len() };
            ensure!(files.len() < FILES && *bytes <= BYTES, "the macro's folder has more than {FILES} files or 64 MB");
            files.push((name, std::fs::read(entry.path())?));
        }
    }
    Ok(())
}

/// What a script may ask for: the console's picture and controller, and what belongs to its own run. All else is
/// refused, above all what names a file of this computer.
fn passes(c: &Command) -> Result<(), &'static str> {
    match c {
        // these leave the game: to the store, other people or rest mode
        Command::Button { button: Button::Ps | Button::Share, .. } => Err("ps and share are the player's own"),
        Command::Button { .. }
        | Command::Stick { .. }
        | Command::Touch { .. }
        | Command::Swipe { .. }
        | Command::ReleaseAll
        | Command::Frame { .. }
        | Command::Osd(_)
        | Command::ShouldStop
        | Command::Quality(None) => Ok(()),
        _ => Err("a macro in Pocketbox cannot do that"),
    }
}

/// Where a script's files go that are there in the next run.
struct Data {
    /// The macro's; None for a trial, which leaves nothing
    folder: Option<PathBuf>,
    screens: usize,
}

impl Data {
    /// The folder `data`, or one in it. Each is a real one: a link would lead elsewhere.
    fn open(&self, under: Option<&str>) -> Result<Option<PathBuf>> {
        let Some(folder) = &self.folder else { return Ok(None) };
        let mut dir = folder.clone();
        for name in [Some(DATA), under].into_iter().flatten() {
            dir.push(name);
            if dir.symlink_metadata().is_err() {
                std::fs::create_dir(&dir)?;
            }
            ensure!(dir.symlink_metadata()?.is_dir(), "{name} in the macro's folder is not a folder");
        }
        Ok(Some(dir))
    }

    fn store(&self, name: &str, bytes: &[u8]) -> Result<()> {
        ensure!(plain(name), "a file is kept under a plain name, not {name}");
        let Some(dir) = self.open(None)? else { return Ok(()) };
        let mut others = 0;
        for e in std::fs::read_dir(&dir)?.flatten().filter(|e| e.file_name() != name) {
            others += e.metadata().ok().filter(|m| m.is_file()).map_or(0, |m| m.len());
        }
        ensure!(others + bytes.len() as u64 <= KEPT, "a macro keeps 50 MB at most");
        replace(&dir, name, bytes)
    }

    fn screen(&mut self, name: &str, w: usize, h: usize, rgb: Vec<u8>) -> Result<()> {
        ensure!(plain(name), "a screen is kept under a plain name, not {name}");
        ensure!(self.screens < SCREENS_KEPT, "{SCREENS_KEPT} screens are kept in a run");
        let Some(dir) = self.open(Some(SCREENS))? else { return Ok(()) };
        if self.screens == 0 {
            // those of the run before
            for e in std::fs::read_dir(&dir)?.flatten() {
                if e.file_type()?.is_file() && e.path().extension().is_some_and(|x| x == "png") {
                    std::fs::remove_file(e.path())?;
                }
            }
        }
        let frame = psconnector::Frame::new(w, h, psconnector::PixelFormat::Rgb8, rgb, 0);
        let size = (w.min(1280), h.min(720));
        let png = psconnector_protocol::png(size.0, size.1, &record::downscale(&frame, record::FULL, size), false)?;
        self.screens += 1;
        replace(&dir, &format!("{:02} {name}.png", self.screens), &png)
    }
}

/// A file's name that is one on every system, and no path.
pub(super) fn plain(name: &str) -> bool {
    let fine = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ');
    (1..=60).contains(&name.chars().count()) && name.chars().all(fine) && !name.starts_with('.') && name.trim() == name
}

/// Puts a file in the place of the one there, whole, and without following a link.
pub(super) fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let new = dir.join(format!(".{name}.new"));
    let _ = std::fs::remove_file(&new);
    let written = std::fs::File::create_new(&new)
        .and_then(|mut f| f.write_all(bytes))
        .and_then(|()| std::fs::rename(&new, dir.join(name)));
    written.inspect_err(|_| drop(std::fs::remove_file(&new))).with_context(|| format!("cannot write {name}"))
}

/// The one connection to the guest, which ends with the script.
#[derive(Default)]
struct Line {
    ended: AtomicBool,
    guest: Mutex<Option<TcpStream>>,
}

impl Line {
    fn end(&self) {
        let guest = self.guest.lock().unwrap();
        self.ended.store(true, Ordering::SeqCst);
        if let Some(guest) = &*guest {
            let _ = guest.shutdown(Shutdown::Both);
        }
    }

    /// Dials the helper once it listens, which a script may never let it, and passes its commands on.
    fn serve(&self, vm: &Machine, port: u16, data: Data) -> Result<()> {
        while vm.wait_for_port(PORT, Duration::from_millis(500)).is_err() {
            if self.ended.load(Ordering::SeqCst) {
                return Ok(());
            }
        }
        let guest = TcpStream::connect((Ipv4Addr::LOCALHOST, vm.port(PORT)?))?;
        {
            let mut kept = self.guest.lock().unwrap();
            if self.ended.load(Ordering::SeqCst) {
                return Ok(());
            }
            *kept = Some(guest.try_clone()?);
        }
        let result = pass_on(guest, port, data);
        // the script closed it, or ended
        while result.is_ok() && !self.ended.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        // its end cuts the line wherever it is
        if self.ended.load(Ordering::SeqCst) { Ok(()) } else { result }
    }
}

/// Answers each line of the guest with the command port's reply, or with why it is not passed on.
fn pass_on(guest: TcpStream, port: u16, mut data: Data) -> Result<()> {
    let window = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
    let mut window = window.with_context(|| format!("no psconnector-view on port {port}"))?;
    window.set_nodelay(true)?;
    guest.set_nodelay(true)?;
    let mut replies = BufReader::new(window.try_clone()?);
    let mut to = guest.try_clone()?;
    let mut lines = BufReader::new(guest);
    loop {
        let mut line = Vec::new();
        if lines.by_ref().take(LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        ensure!(line.ends_with(b"\n"), "the script sent a command that is too long");
        let text = String::from_utf8_lossy(&line);
        // what is for the macro's own folder, and not for the window
        let own: Value = serde_json::from_str(&text).unwrap_or_default();
        let done = if let Some(name) = own["store"].as_str() {
            let size =
                own["bytes"].as_u64().filter(|n| *n <= KEPT).context("the script keeps a file that is too long")?;
            let mut bytes = vec![0; size as usize];
            lines.read_exact(&mut bytes)?;
            Some(data.store(name, &bytes))
        } else if let Some(name) = own["keep"].as_str() {
            window.write_all(Command::Frame { region: None }.to_line().as_bytes())?;
            let mut reply = String::new();
            replies.read_line(&mut reply)?;
            match psconnector_protocol::parse_image_header(&reply) {
                Ok((w, h, n)) => {
                    let mut rgb = vec![0; n];
                    replies.read_exact(&mut rgb)?;
                    Some(data.screen(name, w, h, rgb))
                }
                Err(e) => Some(Err(anyhow!(e))),
            }
        } else {
            None
        };
        if let Some(done) = done {
            let reply = done.map_or_else(|e| format!("err {e:#}\n"), |()| "ok\n".into());
            to.write_all(reply.as_bytes())?;
            continue;
        }
        let command = Command::parse_line(&text);
        let command = command.map_err(|e| e.to_string()).and_then(|c| passes(&c).map(|()| c).map_err(Into::into));
        let command = match command {
            Ok(c) => c,
            Err(why) => {
                to.write_all(format!("err {why}\n").as_bytes())?;
                continue;
            }
        };
        // as read here, not as the script wrote it
        window.write_all(command.to_line().as_bytes())?;
        let mut reply = String::new();
        if replies.read_line(&mut reply)? == 0 {
            bail!("PsConnector closed");
        }
        to.write_all(reply.as_bytes())?;
        if matches!(command, Command::Frame { .. })
            && let Ok((_, _, bytes)) = psconnector_protocol::parse_image_header(&reply)
        {
            let copied = std::io::copy(&mut replies.by_ref().take(bytes as u64), &mut to)?;
            ensure!(copied == bytes as u64, "PsConnector closed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::net::TcpListener;
    use std::sync::Arc;

    /// A stand-in for the window's command port, showing `screen` at 1280 × 720. Keeps what it was sent.
    fn window(screen: Arc<Vec<u8>>) -> (u16, Arc<Mutex<Vec<Value>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut w = s.unwrap();
                let (screen, log) = (screen.clone(), log.clone());
                std::thread::spawn(move || {
                    for line in BufReader::new(w.try_clone().unwrap()).lines().map_while(Result::ok) {
                        let v: Value = serde_json::from_str(&line).unwrap();
                        let reply = match Command::parse_line(&line).unwrap() {
                            Command::Frame { region } => {
                                let [x, y, rw, rh] = region.unwrap_or([0, 0, 1280, 720]).map(|v| v as usize);
                                let mut all = psconnector_protocol::image_header(rw, rh, rw * rh * 3).into_bytes();
                                for row in y..y + rh {
                                    all.extend(&screen[(row * 1280 + x) * 3..(row * 1280 + x + rw) * 3]);
                                }
                                all
                            }
                            Command::ShouldStop => b"ok no\n".to_vec(),
                            Command::Quality(None) => {
                                b"ok {\"quality\":\"720p\",\"width\":1280,\"height\":720}\n".to_vec()
                            }
                            _ => b"ok\n".to_vec(),
                        };
                        log.lock().unwrap().push(v);
                        if w.write_all(&reply).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        (port, sent)
    }

    #[test]
    fn only_the_picture_and_the_controller_pass() {
        let (port, sent) = window(Arc::new(vec![7; 1280 * 720 * 3]));
        let guest = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut script = TcpStream::connect(guest.local_addr().unwrap()).unwrap();
        let passing =
            std::thread::spawn(move || pass_on(guest.accept().unwrap().0, port, Data { folder: None, screens: 0 }));
        let mut replies = BufReader::new(script.try_clone().unwrap());
        let mut ask = |line: &str| {
            script.write_all(format!("{line}\n").as_bytes()).unwrap();
            let mut reply = String::new();
            replies.read_line(&mut reply).unwrap();
            if let Ok((_, _, n)) = psconnector_protocol::parse_image_header(&reply) {
                let mut rgb = vec![0; n];
                replies.read_exact(&mut rgb).unwrap();
                assert!(rgb.iter().all(|b| *b == 7));
            }
            reply
        };
        let good = [
            r#"{"button":"cross"}"#,
            r#"{"stick":"left","x":1,"y":0}"#,
            r#"{"touch":0,"down":true,"x":1,"y":1}"#,
            r#"{"swipe":[0,0,9,9],"ms":16}"#,
            r#"{"release_all":true}"#,
            r#"{"frame":[10,10,4,2]}"#,
            r#"{"frame":true}"#,
            r#"{"osd":"lap"}"#,
            r#"{"should_stop":true}"#,
            r#"{"quality":""}"#,
        ];
        for line in good {
            assert!(ask(line).starts_with("ok"), "{line}");
        }
        let passed = sent.lock().unwrap().len();
        assert_eq!(passed, good.len());
        for line in [
            r#"{"button":"ps"}"#,
            r#"{"button":"share","action":"press"}"#,
            r#"{"snap":"/tmp/a.png"}"#,
            r#"{"screen_snap":"/tmp/a.png"}"#,
            r#"{"picture_snap":"/tmp/a.png"}"#,
            r#"{"play":"/etc/passwd"}"#,
            r#"{"ocr":[]}"#,
            r#"{"thumb":true}"#,
            r#"{"stop":true}"#,
            r#"{"status":true}"#,
            r#"{"standby":true}"#,
            r#"{"macros":true}"#,
            r#"{"macro_run":"lap"}"#,
            r#"{"macro_stop":true}"#,
            r#"{"macro_status":true}"#,
            r#"{"quality":"low"}"#,
            r#"{"video_codec":"h264"}"#,
            r#"{"video_range":"full"}"#,
            r#"{"picture":{"shadows":1}}"#,
            r#"{"picture_save":"a"}"#,
            r#"{"picture_delete":"a"}"#,
            r#"{"settings":true}"#,
            r#"{"settings":{"folders.macros":"/tmp"}}"#,
            r#"{"input_bench":{"seconds":1}}"#,
            r#"{"latency_probe":"right"}"#,
            r#"{"guide_context":true}"#,
            r#"{"guide_open":"https://example.com"}"#,
            r#"{"guide_docs":true}"#,
            r#"{"guide_doc_read":"a"}"#,
            r#"{"guide_doc_write":"a","text":"b"}"#,
            r#"{"jump":true}"#,
            "no json",
        ] {
            assert!(ask(line).starts_with("err"), "{line}");
        }
        assert_eq!(sent.lock().unwrap().len(), passed, "a refused command reached the window");
        drop(ask);
        drop((script, replies));
        passing.join().unwrap().unwrap();
    }

    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("psconnector-script-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn a_script_takes_its_own_files_along() {
        let dir = folder(
            "files",
            &[
                ("macro.json", r#"{"script":"main.py","needs":["text-kor"],"env":{"GOAL":"3"}}"#),
                ("main.py", "print(1)"),
                ("psconnector.py", "old"),
                ("pictures/row/a.png", "a"),
                (".secret", "no"),
                ("__pycache__/x.pyc", "no"),
            ],
        );
        let outside = folder("outside", &[("key", "secret")]);
        #[cfg(all(test, unix))]
        {
            std::os::unix::fs::symlink(outside.join("key"), dir.join("key")).unwrap();
            std::os::unix::fs::symlink(&outside, dir.join("all")).unwrap();
        }
        let s = Script::read(&dir).unwrap();
        let mut names: Vec<_> = s.files.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["macro.json", "main.py", "pictures/row/a.png", "psconnector.py"]);
        assert!(s.files.iter().any(|(n, b)| n == "psconnector.py" && b == HELPER.as_bytes()));
        assert_eq!(s.env, [("GOAL".to_string(), "3".to_string())]);
        // the player approves what is not what it stored itself
        let now = || Script::read(&dir).unwrap().digest();
        let (before, put) = (now(), |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap());
        std::fs::create_dir(dir.join("data")).unwrap();
        put("data/count", "7");
        assert_eq!((now(), before.len()), (before.clone(), 64));
        put("main.py", "print(2)");
        assert_ne!(now(), before);
        assert!(play(&dir, Some(&before), 1).unwrap_err().to_string().contains("changed after you approved"));
        put("main.py", "print(1)");
        assert_eq!(now(), before);
        std::fs::rename(dir.join("pictures/row/a.png"), dir.join("pictures/row/b.png")).unwrap();
        assert_ne!(now(), before);
        std::fs::write(dir.join("macro.json"), r#"{"script":"gone.py"}"#).unwrap();
        assert!(Script::read(&dir).is_err());
        std::fs::write(dir.join("macro.json"), r#"{"script":"main.py","needs":["curl"]}"#).unwrap();
        assert!(Script::read(&dir).is_err());
        for d in [dir, outside] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// From the runner behind the bar to the guest and back: started, its output in the log, stopped, cleaned up.
    #[test]
    #[ignore = "needs a signed build in PSCONNECTOR_TEST_PROGRAM and a disk named for the test"]
    fn the_bar_starts_and_stops_a_script() {
        parts::tests::test_disk();
        assert!(std::env::var_os("PSCONNECTOR_TEST_PROGRAM").is_some());
        let (port, sent) = window(Arc::new(Vec::new()));
        let main = "import time\nfrom psconnector import PS\nwith PS() as ps:\n    try:\n        ps.press('cross')\n        \
                    print('holding')\n        while True: time.sleep(1)\n    finally:\n        ps.release_all()\n        \
                    print('let go')\n";
        let root = folder("bar", &[("lap/macro.json", r#"{"script":"main.py"}"#), ("lap/main.py", main)]);
        let mut runner =
            super::super::Runner::new(super::super::load_macros(std::slice::from_ref(&root), &[]), Vec::new(), port);
        let wait = |runner: &mut super::super::Runner, text: &str| {
            let end = std::time::Instant::now() + Duration::from_secs(60);
            while !runner.log.lock().unwrap().iter().any(|l| l.contains(text)) {
                assert!(std::time::Instant::now() < end, "no {text}: {:?}", runner.log.lock().unwrap());
                runner.poll();
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // as an AI starts it: one changed since the player's yes does not run
        let lap = runner.macros.as_ref().unwrap()[0].clone();
        runner.start_approved(&lap, Default::default(), Some("0")).unwrap();
        wait(&mut runner, "changed after you approved it");
        wait(&mut runner, "exit code 2");
        let digest = Script::read(&root.join("lap")).unwrap().digest();
        runner.start_approved(&lap, Default::default(), Some(&digest)).unwrap();
        wait(&mut runner, "holding");
        runner.stop();
        wait(&mut runner, "exited normally");
        wait(&mut runner, "let go");
        let last = sent.lock().unwrap().last().cloned();
        assert_eq!(last, Some(json!({"release_all": true})));
        std::fs::remove_dir_all(root).unwrap();
    }

    const TRY: &str = r#"
import os, socket, subprocess, sys
import numpy as np
from psconnector import PS, PSError
with PS() as ps, PS() as same:
    print('chosen', ps.option('왕') + 1, ps.option('safe'), ps.option('gone', 'nothing'))
    print('goal', os.environ['GOAL'], 'file', open('pictures/note.txt').read())
    ps.osd('hello'); same.tap('cross', hold=0.01)
    for name, f in (('standby', ps.standby), ('snap', lambda: ps.snap('/tmp/x')), ('ps', lambda: ps.tap('ps'))):
        try:
            f(); print('PASSED', name)
        except PSError as e:
            print('refused', name)
    whole = ps.frame_array()
    mark = ps.frame_array(region=(600, 300, 40, 40))
    assert (whole[300:340, 600:640] == mark).all()
    np.save('mark.npy', mark)
    at = ps.find(np.load('mark.npy'), region=(500, 250, 300, 200))
    print('found', at.x, at.y, round(at.score, 2), ps.find(mark, region=(0, 0, 200, 200)))
    print('waited', ps.wait_for(mark, region=(560, 260, 200, 200), timeout=3) is not None)
    print('read', ps.ocr(rel=(0, 0, 0.3, 0.1)))
    print('before', ps.stored('count'))
    ps.store('count', '7'); ps.store('pic.bin', bytes(range(256)) * 300)
    print('stored', ps.stored('count'), len(ps.stored('pic.bin')))
    ps.keep('title'); ps.keep('again')
    for bad in ('../x', '/x', '.x', 'a/b'):
        try:
            ps.store(bad, 'x'); print('PASSED', bad)
        except (PSError, ValueError):
            pass
    ps.play('way.json', wait=False); print('playing', ps.playing())
    while ps.playing(): pass
    ps.play([{'t': 0, 'b': 'l1', 'a': 'press'}, {'t': 0.01, 'b': 'l1', 'a': 'release'}])
try:
    socket.create_connection(('1.1.1.1', 443), timeout=3); print('PASSED network')
except OSError:
    print('refused network')
sys.exit(3)
"#;

    /// A script sees, finds, presses and reads in a real guest, and reaches nothing else.
    #[test]
    #[ignore = "starts a guest from a disk named for the test, and downloads to it the first time"]
    fn a_script_runs_in_a_guest() {
        parts::tests::test_disk();
        // letters drawn as a game has them at the top left, something to find in the middle, flat elsewhere
        let mut screen = vec![30u8; 1280 * 720 * 3];
        let (w, h, text) = super::super::record::read_png(Path::new("tests/data/menu-title.png")).unwrap();
        for y in 0..h {
            screen[y * 1280 * 3..][..w * 3].copy_from_slice(&text[y * w * 3..][..w * 3]);
        }
        for (x, y) in (0..40).flat_map(|y| (0..40).map(move |x| (x, y))) {
            let v = if (x - 20i32).pow(2) + (y - 15i32).pow(2) < 150 { 240 } else { (x * 3) as u8 };
            screen[((300 + y as usize) * 1280 + 600 + x as usize) * 3..][..3].fill(v);
        }
        let (port, sent) = window(Arc::new(screen));
        let dir = folder(
            "guest",
            &[
                (
                    "macro.json",
                    &json!({"script": "main.py", "needs": ["text", "text-kor"], "env": {"GOAL": 3},
                        "options": [{"key": "왕", "max": 9}, {"key": "safe", "default": true}]})
                    .to_string(),
                ),
                ("main.py", TRY),
                ("pictures/note.txt", "한글"),
                ("data/count", "6"),
                (
                    "way.json",
                    r#"{"events":[{"t":0.3,"b":"down","a":"press"},{"t":0.35,"b":"down","a":"release"},{"t":0.4,"b":"ps","a":"press"},{"t":0.45,"s":"left","x":1,"y":0}]}"#,
                ),
            ],
        );
        let script = Script::read(&dir).unwrap();
        let chosen = script.values(json!({"왕": 5}).as_object().unwrap()).unwrap();
        let vm = parts::machine(&script.needs, PORT, parts::tests::ALONE).unwrap();
        let mut log = Vec::new();
        let started = std::time::Instant::now();
        let code = script.play(&vm, port, &chosen, Some(&dir), &|| false, &mut log).unwrap();
        let log = String::from_utf8(log).unwrap();
        eprintln!("{:.1} s\n{log}", started.elapsed().as_secs_f64());
        assert_eq!(code, 3);
        assert!(!log.contains("PASSED"));
        for line in [
            "chosen 6 True nothing",
            "goal 3 file 한글",
            "refused standby",
            "refused snap",
            "refused ps",
            "found 620 320 1.0 None",
            "waited True",
            "마음가짐 선택",
            "refused network",
            "before b'6'",
            "stored b'7' 76800",
            "playing True",
        ] {
            assert!(log.contains(line), "{line}");
        }
        let sent = sent.lock().unwrap();
        assert!(sent.iter().any(|v| v["osd"] == "hello") && sent.iter().any(|v| v["button"] == "cross"));
        assert!(!sent.iter().any(|v| v["button"] == "ps" || v.get("standby").is_some() || v.get("snap").is_some()));
        for (key, value) in [("button", "down"), ("button", "l1"), ("stick", "left")] {
            assert!(sent.iter().any(|v| v[key] == value), "{value}");
        }
        drop(sent);
        assert_eq!(std::fs::read(dir.join("data/count")).unwrap(), b"7");
        assert_eq!(std::fs::read(dir.join("data/pic.bin")).unwrap().len(), 76800);
        let mut screens: Vec<_> =
            std::fs::read_dir(dir.join("data/screens")).unwrap().map(|e| e.unwrap().file_name()).collect();
        screens.sort();
        assert_eq!(screens, ["01 title.png", "02 again.png"]);
        vm.stop().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
