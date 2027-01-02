//! AIs that are a command line program. Each runs in a guest of its own, on a disk with its login and sessions, and
//! reaches its service and nothing else. What differs between them is a [`Program`]; [`Cli`] makes it an [`Ai`].
pub(super) mod bridge;
mod install;
mod kept;
mod login;

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use kept::Kept;
use pocketbox::machine::Process;
use pocketbox::{Machine, Output};

use super::ai::{Access, Account, Accounts, Ai, Answer, Failure, History, Installs, Model, Opened};
use super::tools::Tools;
use super::{Question, Stop, login as handle};

/// What differs between AIs that are a command line program.
pub(super) trait Program: Sync {
    /// Names its disk, `agents/<id>.qcow2`. Never changes.
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// Its program, which also says its version with `--version`
    fn program(&self) -> &'static str;
    fn env(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    /// This computer's time zone as its program takes it in `TZ`: the guest has no time zone files and is at UTC, and
    /// the program tells the player when an allowance comes back.
    fn zone(&self) -> String {
        posix_zone(chrono::Local::now().offset().local_minus_utc())
    }
    /// The hosts of its service, with those under them. The guest reaches no others.
    fn hosts(&self) -> &'static [&'static str];

    /// Asks whether it is signed in; [`Program::signed_in`] reads the output, None when that says neither.
    fn status(&self) -> &'static [&'static str];
    fn signed_in(&self, out: &Output) -> Option<bool>;
    /// Signs in with a page in the player's browser. The account there is stays until the new one works.
    fn login(&self) -> &'static [&'static str];
    /// Finds that page in what the sign-in printed so far, whole lines without colours.
    fn login_page(&self, printed: &str) -> Option<LoginPage>;
    fn logout(&self) -> &'static [&'static str];

    /// Prints the models the account has; [`Program::models`] reads that. None when it has no such command.
    fn list_models(&self) -> Option<&'static [&'static str]> {
        None
    }
    /// All the player can choose from, by the names they are known by. Empty when `printed` does not tell.
    fn models(&self, printed: &str) -> Vec<Model>;
    /// The command that answers the question on its standard input: in `session` or a new one, with no tools
    /// but [`TOOLS`](super::tools::TOOLS), and those only `with_tools`.
    fn turn(&self, model: Option<&str>, session: Option<&str>, with_tools: bool) -> Vec<String>;
    /// The session and the answer in what it printed so far. None until it has said all of it: the player reads the
    /// answer then, without waiting for the program to end.
    fn answer(&self, printed: &str) -> Option<Answer>;
    /// What it said last about what it is doing, in what it printed so far.
    fn saying(&self, printed: &str) -> Option<String>;
    /// Why it ended with an error, from what it printed.
    fn failure(&self, printed: &str) -> Failure;

    fn release(&self) -> &'static dyn Release;
}

/// Where an AI's maker publishes its program.
pub(super) trait Release: Sync {
    /// The page that tells the newest version
    fn latest(&self) -> &'static str;
    fn read(&self, page: &str) -> Option<Version>;
    /// The hosts it is downloaded from
    fn hosts(&self) -> &'static [&'static str];
    /// Alpine packages it needs
    fn packages(&self) -> &'static [&'static str] {
        &[]
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Version {
    pub number: String,
    pub files: Vec<File>,
}

/// One program in a `.tar.gz`.
#[derive(Debug, PartialEq)]
pub(super) struct File {
    pub url: String,
    pub digest: Digest,
    /// Its path in the archive, and its name here
    pub member: &'static str,
    pub name: &'static str,
}

/// In lower-case hexadecimal
#[derive(Debug, PartialEq)]
pub(super) enum Digest {
    Sha256(String),
    Sha512(String),
}

#[derive(Debug, PartialEq)]
pub(super) struct LoginPage {
    pub url: String,
    /// The code to enter there
    pub code: Option<String>,
}

/// Where the installed versions are in a guest, `current` pointing at the one in use.
pub(super) const PROGRAMS: &str = "/opt/ai";
/// Where a program is looked for after that: disks from before have it in a usual place. The guest's own path
/// also has stand-ins, which download the program they are named after when they are run; those are not wanted.
const USUAL: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$HOME/.local/bin";

/// An AI that is a program in a guest.
pub(super) struct Cli {
    program: &'static dyn Program,
    /// Held by who uses the disk, with the machine that is still on from the last answer
    one: Mutex<Option<Kept>>,
}

impl Ai for Cli {
    fn id(&self) -> &'static str {
        self.program.id()
    }

    fn name(&self) -> &'static str {
        self.program.name()
    }

    fn open(&self, game: &str) -> Result<Opened, String> {
        let nothing = || Opened { access: Access::NotInstalled, models: Vec::new(), history: History::default() };
        let mut one = self.lock();
        let disk = self.disk();
        if !disk.try_exists().map_err(|e| format!("Cannot open the agent disk: {e}"))? {
            return Ok(nothing());
        }
        let look = |vm: &Machine| {
            if !self.installed(vm)? {
                return Ok(nothing());
            }
            let history = history(vm, game)?;
            let access = self.account(vm)?.map_or(Access::SignedOut, Access::Ready);
            let models = if access == Access::SignedOut { Vec::new() } else { self.models(vm) };
            Ok(Opened { access, models, history })
        };
        if let Some(kept) = one.take().and_then(Kept::again) {
            let result = look(&kept.vm);
            *one = Some(kept);
            return result.map_err(|e: &str| e.to_owned());
        }
        // its service tells which models the account has
        let vm = self.online().start().map_err(|e| not_opened(&e))?;
        let result = look(&vm);
        vm.stop().map_err(|_| "Cannot close the agent disk.")?;
        result.map_err(|e: &str| e.to_owned())
    }

    fn ask(
        &self,
        question: &Question,
        model: Option<&str>,
        tools: Option<&mut Tools>,
        stop: &Stop,
        saying: &dyn Fn(&str),
    ) -> Result<Answer, Failure> {
        let disk = self.disk();
        if !disk.is_file() {
            return Err(format!("{} is not installed.", self.name()).into());
        }
        let mut one = self.lock();
        stop.check()?;
        let vm = match one.take().and_then(Kept::again) {
            Some(kept) => kept.vm,
            None => self.online().publish(bridge::PORT).start().map_err(|e| not_opened(&e))?,
        };
        match self.turn(&vm, question, model, tools, stop, saying) {
            Ok((answer, program)) => {
                *one = Some(Kept::new(vm, program));
                drop(one);
                kept::look_after();
                Ok(answer)
            }
            Err(why) => {
                vm.stop().map_err(|_| "Pocketbox could not close cleanly.")?;
                Err(why)
            }
        }
    }

    fn accounts(&self) -> Option<&dyn Accounts> {
        Some(self)
    }

    fn installs(&self) -> Option<&dyn Installs> {
        Some(self)
    }

    fn is_idle(&self) -> bool {
        kept::now(&self.one).is_some_and(|one| one.is_none())
    }
}

impl Accounts for Cli {
    fn sign_in(&self, page: &Sender<handle::State>, codes: &Receiver<String>) -> (Result<(), String>, Account) {
        login::change(self, Some((page, codes)))
    }

    fn sign_out(&self) -> (Result<(), String>, Account) {
        login::change(self, None)
    }
}

impl Installs for Cli {
    fn install(&self, doing: &dyn Fn(String), stop: &Stop) -> Result<(String, bool), String> {
        install::install(self, doing, stop)
    }

    fn remove(&self) -> Result<(), String> {
        let _one = self.lock_free();
        remove_disk(&self.disk())
    }
}

/// All an AI has is on its disk. One that is not there is removed already.
fn remove_disk(disk: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(disk) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Cannot remove it: {e}")),
        _ => Ok(()),
    }
}

impl Cli {
    pub(super) const fn new(program: &'static dyn Program) -> Self {
        Self { program, one: Mutex::new(None) }
    }

    fn turn(
        &self,
        vm: &Machine,
        question: &Question,
        model: Option<&str>,
        tools: Option<&mut Tools>,
        stop: &Stop,
        saying: &dyn Fn(&str),
    ) -> Result<(Answer, Process), Failure> {
        stop.check()?;
        let previous = question.session.as_deref().filter(|id| valid_id(id));
        if !self.authenticated(vm)? {
            return Err(Failure::SignedOut);
        }
        let args = self.program.turn(model, previous, tools.is_some());
        let prompt = question.prompt(tools.as_deref().map(Tools::about).as_deref());
        let mut said = None;
        let answered = |printed: &str| {
            let now = self.program.saying(printed);
            if now != said {
                now.iter().for_each(|now| saying(now));
                said = now;
            }
            self.program.answer(printed).is_some()
        };
        let said = run(self.command(vm, &args), vm, prompt.into_bytes(), tools, stop, answered);
        stop.check()?;
        let said = said.ok_or("Agent did not finish. Check the installation and try again.")?;
        if said.failed {
            return Err(self.program.failure(&said.printed));
        }
        let answer = self.program.answer(&said.printed).filter(|a| valid_id(&a.session) && !a.text.is_empty());
        let answer = answer.ok_or("No completed answer or session ID.")?;
        if previous.is_some_and(|p| p != answer.session) {
            return Err("The agent opened a different chat.".into());
        }
        Ok((answer, said.process))
    }

    /// Not worth an error: without a list the program answers with its own choice.
    fn models(&self, vm: &Machine) -> Vec<Model> {
        let Some(list) = self.program.list_models() else { return self.program.models("") };
        let out = self.command(vm, list).timeout(Duration::from_secs(10)).output();
        let models = self.program.models(&out.ok().filter(|o| o.code == 0).map(|o| o.text()).unwrap_or_default());
        if models.is_empty() {
            log::warn!("{} did not tell its models", self.name());
        }
        models
    }

    fn authenticated(&self, vm: &Machine) -> Result<bool, &'static str> {
        let failed = "Cannot check the sign-in.";
        let out =
            self.command(vm, self.program.status()).timeout(Duration::from_secs(10)).output().map_err(|_| failed)?;
        self.program.signed_in(&out).ok_or(failed)
    }

    /// Which sign-in an AI has: a mark made at each, empty for one from before there were marks. None when it is
    /// signed out. A session belongs to the sign-in it was started with.
    fn account(&self, vm: &Machine) -> Result<Option<String>, &'static str> {
        if !self.authenticated(vm)? {
            return Ok(None);
        }
        let out = vm
            .command(["sh", "-ec", "if [ -f .psconnector/account ]; then cat .psconnector/account; fi"])
            .timeout(Duration::from_secs(8))
            .output()
            .map_err(|_| "Cannot check the sign-in.")?;
        Ok(Some(out.text().trim().to_owned()))
    }

    /// One VM at a time per disk: a chat opened during another game's answer waits for it instead of failing.
    fn lock(&self) -> MutexGuard<'_, Option<Kept>> {
        self.one.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The same, with no machine on, for who starts another on the disk.
    fn lock_free(&self) -> MutexGuard<'_, Option<Kept>> {
        let mut one = self.lock();
        if let Some(kept) = one.take() {
            kept.close();
        }
        one
    }

    /// The player's disk, or the one a test names, as in `PSCONNECTOR_CODEX_DISK`. A test that names none has none:
    /// it never opens the player's.
    fn disk(&self) -> std::path::PathBuf {
        let id = self.program.id();
        let folder = if cfg!(test) { "/no-disk-for-tests".into() } else { psconnector_protocol::settings::dir() };
        std::env::var_os(format!("PSCONNECTOR_{}_DISK", id.to_uppercase()))
            .map(Into::into)
            .unwrap_or_else(|| folder.join(format!("agents/{id}.qcow2")))
    }

    /// Its machine, which reaches its service and nothing else.
    fn online(&self) -> pocketbox::machine::Start {
        let start = Machine::open(self.disk()).memory(2048).cpus(4);
        self.program.hosts().iter().fold(start, |s, host| s.allow_host(*host))
    }

    /// A command of the AI in its machine, with the version in use found first.
    fn command<'a>(&self, vm: &'a Machine, args: &[impl AsRef<str>]) -> pocketbox::machine::Command<'a> {
        let find = format!(r#"PATH="{PROGRAMS}/current:{USUAL}"; export PATH; exec "$@""#);
        let start = ["sh", "-c", &find, "ai"].into_iter();
        let command = vm.command(start.chain(args.iter().map(AsRef::as_ref)));
        let command = command.env("TZ", self.program.zone());
        self.program.env().iter().fold(command, |c, (name, value)| c.env(*name, *value))
    }

    /// Whether its program is on its disk.
    fn installed(&self, vm: &Machine) -> Result<bool, &'static str> {
        let find = ["sh", "-c", r#"command -v "$1" >/dev/null || echo none"#, "find", self.program.program()];
        let out = self.command(vm, &find).timeout(Duration::from_secs(8)).output();
        let out = out.ok().filter(|o| o.code == 0).ok_or("Cannot look into the agent disk.")?;
        Ok(out.text().trim().is_empty())
    }

    /// The version in use, None when it is not installed.
    fn version(&self, vm: &Machine) -> Option<String> {
        let out = self.command(vm, &[self.program.program(), "--version"]).timeout(Duration::from_secs(20)).output();
        let text = out.ok().filter(|o| o.code == 0)?.text();
        text.split_whitespace().find(|w| w.starts_with(|c: char| c.is_ascii_digit())).map(str::to_owned)
    }
}

/// A zone `secs` east of UTC as POSIX writes it, where the sign counts west: `<+0900>-9:00`.
fn posix_zone(secs: i32) -> String {
    let (sign, west) = if secs < 0 { ('-', '+') } else { ('+', '-') };
    let (h, m) = (secs.abs() / 3600, secs.abs() / 60 % 60);
    format!("<{sign}{h:02}{m:02}>{west}{h}:{m:02}")
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id
            .bytes()
            .enumerate()
            .all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
}

fn history(vm: &Machine, game: &str) -> Result<History, &'static str> {
    if game.is_empty() || !game.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) {
        return Err("Invalid game ID.");
    }
    let script = r#"file=".psconnector/$1.thread"; if test -f "$file"; then head -c 1048577 "$file"; fi"#;
    let out = vm
        .command(["sh", "-ec", script, "thread", game])
        .timeout(Duration::from_secs(8))
        .output()
        .map_err(|_| "Cannot access chat history.")?;
    if out.code != 0 {
        return Err("Cannot read the chat session.");
    }
    // Earlier builds kept just a UUID.
    if valid_id(&out.text()) {
        return Ok(History { id: out.text(), turns: vec![] });
    }
    // one that does not read is not worth keeping the player from asking
    Ok(serde_json::from_slice::<History>(&out.stdout).ok().filter(|h| valid_id(&h.id)).unwrap_or_default())
}

/// Why a disk did not start, in words the player can act on.
fn not_opened(e: &pocketbox::Error) -> String {
    if e.kind() == pocketbox::ErrorKind::Busy {
        return "Another program is using the agent disk. Close it and try again.".into();
    }
    log::warn!("cannot start an agent disk: {e}");
    "Cannot start the agent disk. Try again.".into()
}

/// What a program printed until it had answered, or until it ended.
struct Said {
    printed: String,
    /// It ended with an error
    failed: bool,
    /// It may still be putting its session away
    process: Process,
}

/// Runs the AI's program with its tools until it has `answered` with what it printed, asked each time there is more, or
/// ends. None if it did neither
/// in time or was stopped; then the machine is stopped too, so that nothing goes on in it or waits for it.
fn run(
    command: pocketbox::machine::Command<'_>,
    vm: &Machine,
    input: Vec<u8>,
    tools: Option<&mut Tools>,
    stop: &Stop,
    mut answered: impl FnMut(&str) -> bool,
) -> Option<Said> {
    let line = bridge::Line::default();
    let time = tools.as_deref().map(Tools::time);
    std::thread::scope(|scope| {
        let relay = tools.map(|t| scope.spawn(|| bridge::serve(t, vm, &line)));
        let said = command.input(input).spawn().ok().and_then(|process| {
            let start = Instant::now();
            time.iter().for_each(|t| t.begin());
            // a tool may give the answer more time while it works
            let over = || time.as_ref().map_or(start.elapsed() >= Duration::from_secs(120), |t| t.is_over());
            let mut before = 0;
            while !stop.is_set() && !over() {
                match process.wait_timeout(Duration::from_millis(100)) {
                    Ok(None) => {}
                    ended => {
                        let out = ended.ok().flatten()?;
                        return Some(Said { printed: out.text(), failed: out.code != 0, process });
                    }
                }
                let printed = process.text();
                if printed.len() != before && answered(&printed) {
                    return Some(Said { printed, failed: false, process });
                }
                before = printed.len();
            }
            // time to put its session away
            process.stop(Duration::from_secs(1));
            let _ = process.wait_timeout(Duration::from_secs(2));
            None
        });
        if said.is_none() {
            let _ = vm.stop();
        }
        line.end();
        if let Some(h) = relay
            && !matches!(h.join(), Ok(Ok(())))
            && said.is_some()
        {
            log::warn!("The agent MCP connection ended with an error.");
        }
        said
    })
}

/// The error a program printed last as JSON, one object a line; empty when there is none.
pub(super) fn last_error(printed: &str) -> String {
    let error = printed.lines().rev().find_map(|line| {
        let v = serde_json::from_str::<serde_json::Value>(line).ok()?;
        [&v["error"]["message"], &v["message"], &v["result"]].into_iter().find_map(|m| m.as_str().map(str::to_owned))
    });
    error.unwrap_or_default()
}

/// Sorts an error by the words its program uses for each kind.
pub(super) fn sorted(error: &str, limit: &[&str], signed_out: &[&str], model: &[&str]) -> Failure {
    let lower = error.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(limit) {
        Failure::Limit(error.chars().take(300).collect())
    } else if has(model) {
        Failure::Model
    } else if has(signed_out) {
        Failure::SignedOut
    } else {
        log::warn!("The agent failed: {}", error.chars().take(300).collect::<String>());
        "Agent failed. Check login and network, or start a new chat.".into()
    }
}

/// `sha512-<base64>`, as npm writes a digest, or `sha256:<hex>`, as GitHub does.
pub(super) fn digest(text: &str) -> Option<Digest> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let hex =
        |s: &str, len: usize| (s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_lowercase());
    if let Some(base64) = text.strip_prefix("sha512-") {
        let bytes = STANDARD.decode(base64).ok()?;
        hex(&bytes.iter().map(|b| format!("{b:02x}")).collect::<String>(), 128).map(Digest::Sha512)
    } else {
        hex(text.strip_prefix("sha256:")?, 64).map(Digest::Sha256)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::agent::providers;

    /// The program a live test is for, on the disk named for it.
    pub(super) fn cli() -> &'static Cli {
        providers::PROGRAMS.into_iter().find(|c| c.id() == crate::agent::tests::id()).unwrap()
    }

    /// The disk has all of the last answer: a test may end right after it.
    pub(in crate::agent) fn settle() {
        if let Some(kept) = cli().lock().as_mut() {
            assert!(kept.settle());
        }
    }

    /// Turns the machine off.
    pub(in crate::agent) fn shut() {
        drop(cli().lock_free());
    }

    #[test]
    fn a_program_gets_and_reaches_no_more_than_it_needs() {
        for c in providers::PROGRAMS {
            let p = c.program;
            let hosts = p.hosts().iter().chain(p.release().hosts());
            assert!(hosts.into_iter().all(|h| h.contains('.') && !h.contains('*')));
            let turn = p.turn(Some("the-model"), Some("the-session"), true).join(" ");
            assert!(turn.contains("the-session") && turn.contains("--model the-model"));
            assert!(crate::agent::tools::TOOLS.iter().all(|t| turn.contains(t)));
            let bare = p.turn(None, None, false).join(" ");
            assert!(!bare.contains("guide_doc") && !bare.contains("--model"));
            assert!(matches!(p.failure("not json"), Failure::Other(_)));
        }
    }

    #[test]
    fn a_zone_is_written_as_the_guest_reads_it() {
        assert_eq!(posix_zone(9 * 3600), "<+0900>-9:00");
        assert_eq!(posix_zone(-(3 * 3600 + 1800)), "<-0330>+3:30");
        assert_eq!(posix_zone(0), "<+0000>-0:00");
    }

    #[test]
    #[ignore = "requires an embedded Pocketbox guest"]
    fn stopping_ends_the_program_and_frees_the_disk() {
        let path = std::env::temp_dir().join(format!("ps-stop-{}.qcow2", std::process::id()));
        let open = || Machine::open(&path).memory(256).cpus(1).publish(bridge::PORT);
        let stop = Stop::default();
        let mut tools = crate::agent::tools::tests::synthetic();
        let vm = open().create(8 << 30).unwrap().start().unwrap();
        let took = std::thread::scope(|scope| {
            let at = scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(1));
                stop.now();
                Instant::now()
            });
            // never listens for its tools, and does not want to end
            let stubborn = ["sh", "-c", "trap '' TERM; while :; do sleep 1; done"];
            assert!(run(vm.command(stubborn), &vm, Vec::new(), Some(&mut tools), &stop, |_| false).is_none());
            at.join().unwrap().elapsed()
        });
        let _ = vm.stop();
        assert!(took < Duration::from_secs(8), "{took:?}");
        let vm = open().start().unwrap();
        let echo = vm.command(["sh", "-c", "echo hello; sleep 30"]);
        let said = run(echo, &vm, Vec::new(), None, &Stop::default(), |p| p.ends_with('\n')).unwrap();
        assert_eq!(said.printed.trim(), "hello");
        assert!(said.process.wait_timeout(Duration::ZERO).unwrap().is_none(), "its answer did not wait for its end");
        vm.stop().unwrap();
        std::fs::remove_file(path).unwrap();
        eprintln!("stopped in {took:?}");
    }

    /// What the disk named for the test is ready for, and its models.
    #[test]
    #[ignore = "requires a disposable agent disk"]
    fn a_disk_tells_its_models() {
        let start = Instant::now();
        let opened = cli().open("Test").unwrap();
        let signed_out = opened.access == Access::SignedOut;
        eprintln!("signed out: {signed_out}, in {:?}", start.elapsed());
        opened.models.iter().for_each(|m| eprintln!("{m:?}"));
        assert_eq!(opened.models.is_empty(), signed_out);
        assert_eq!(opened.models.iter().filter(|m| m.start).count(), usize::from(!signed_out));
    }

    #[test]
    fn removing_takes_the_disk_and_nothing_beside_it() {
        let folder = std::env::temp_dir().join(format!("ps-remove-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (disk, other) = (folder.join("one.qcow2"), folder.join("two.qcow2"));
        std::fs::write(&disk, "1").unwrap();
        std::fs::write(&other, "2").unwrap();
        assert_eq!(remove_disk(&disk), Ok(()));
        assert!(!disk.exists() && other.exists());
        assert_eq!(remove_disk(&disk), Ok(()), "again");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn digests_are_read_or_refused() {
        assert_eq!(digest(&format!("sha256:{}", "AB".repeat(32))), Some(Digest::Sha256("ab".repeat(32))));
        assert_eq!(digest("sha256:ab"), None);
        assert_eq!(digest("sha512-AAAA"), None);
        assert_eq!(digest("md5:ab"), None);
    }
}
