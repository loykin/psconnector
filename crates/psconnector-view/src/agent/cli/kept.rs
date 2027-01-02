//! An AI's machine stays on after an answer, so that the next question does not wait for it to start. It goes off
//! when the player has asked nothing for a while, when another AI has answered since, before its disk is installed on
//! or signed in or out, and when PsConnector closes.
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
use std::thread::Thread;
use std::time::{Duration, SystemTime};

use pocketbox::Machine;
use pocketbox::machine::Process;

use crate::agent::QUITTING;
use crate::agent::providers::PROGRAMS;

/// How long it waits for another question
const WAITS: Duration = Duration::from_secs(300);
/// How long a program has to end once it has answered
const ENDS: Duration = Duration::from_secs(5);

pub(super) struct Kept {
    pub vm: Machine,
    /// The program that gave the last answer, until it has ended and the disk has all it wrote
    ending: Option<Process>,
    /// By the clock on the wall, which goes on while the computer sleeps
    answered: SystemTime,
}

impl Kept {
    pub fn new(vm: Machine, answered: Process) -> Self {
        Self { vm, ending: Some(answered), answered: SystemTime::now() }
    }

    /// Lets the last program end and the disk get all it wrote: the disk is whole then, even if PsConnector is
    /// killed. False when that did not work.
    pub fn settle(&mut self) -> bool {
        let Some(process) = self.ending.take() else { return true };
        matches!(process.wait_timeout(ENDS), Ok(Some(_)))
            && self.vm.command(["sync"]).timeout(ENDS).output().is_ok_and(|o| o.code == 0)
    }

    fn waited_enough(&self) -> bool {
        self.answered.elapsed().map_or(true, |t| t > WAITS)
    }

    /// It answers, and its clock did not stand still while the computer slept: a sign-in is judged by it.
    fn is_awake(&self) -> bool {
        let out = self.vm.command(["date", "+%s"]).timeout(Duration::from_secs(3)).output();
        let Some(there) = out.ok().and_then(|o| o.text().trim().parse::<u64>().ok()) else { return false };
        let here = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        here.abs_diff(there) < 60
    }

    /// Itself when it can be used again. Otherwise it is off afterwards.
    pub fn again(mut self) -> Option<Self> {
        if !self.waited_enough() && self.settle() && self.is_awake() {
            return Some(self);
        }
        self.close();
        None
    }

    pub fn close(mut self) {
        self.settle();
        if let Err(e) = self.vm.stop() {
            log::warn!("an agent disk did not close: {e}");
        }
    }
}

/// What a lock holds, also when its last holder panicked. None while another has it.
pub(super) fn now(one: &Mutex<Option<Kept>>) -> Option<MutexGuard<'_, Option<Kept>>> {
    match one.try_lock() {
        Ok(one) => Some(one),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// Has the machines that are on looked after. To be called once there is a new one.
pub(super) fn look_after() {
    static KEEPER: OnceLock<Thread> = OnceLock::new();
    KEEPER.get_or_init(|| std::thread::spawn(|| keeper()).thread().clone()).unpark();
}

fn keeper() -> ! {
    loop {
        let latest = PROGRAMS.iter().filter_map(|c| Some(now(&c.one)?.as_ref()?.answered)).max();
        let mut on = false;
        for cli in PROGRAMS {
            // one that is in use may have a machine that is on
            let Some(mut one) = now(&cli.one) else {
                on = true;
                continue;
            };
            let Some(mut kept) = one.take() else { continue };
            let settled = kept.settle();
            if !settled || kept.waited_enough() || latest > Some(kept.answered) || QUITTING.load(Ordering::SeqCst) {
                kept.close();
            } else {
                *one = Some(kept);
                on = true;
            }
        }
        if on {
            std::thread::sleep(Duration::from_millis(250));
        } else {
            std::thread::park();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an embedded Pocketbox guest"]
    fn a_machine_is_used_again_unless_it_is_stale() {
        let path = std::env::temp_dir().join(format!("ps-kept-{}.qcow2", std::process::id()));
        let open = || Machine::open(&path).memory(256).cpus(1);
        let boot = |vm: &Machine| vm.run(["cat", "/proc/sys/kernel/random/boot_id"]).unwrap().text();
        let vm = open().create(8 << 30).unwrap().start().unwrap();
        let first = boot(&vm);
        // it has answered, and takes a moment to put its session away
        let write = vm.command(["sh", "-c", "sleep 1; echo kept > session"]).spawn().unwrap();
        let mut kept = Kept::new(vm, write).again().unwrap();
        assert_eq!(boot(&kept.vm), first);
        assert_eq!(kept.vm.run(["cat", "session"]).unwrap().text(), "kept\n");

        kept.answered = SystemTime::now() - WAITS - Duration::from_secs(1);
        assert!(kept.again().is_none(), "nothing was asked for a while");

        let vm = open().start().unwrap();
        vm.command(["date", "-s", "2020-01-01"]).user("root").output().unwrap().success().unwrap();
        let done = vm.command(["true"]).spawn().unwrap();
        assert!(Kept::new(vm, done).again().is_none(), "its clock stood still");

        let vm = open().start().unwrap();
        let stays = vm.command(["sleep", "60"]).spawn().unwrap();
        assert!(Kept::new(vm, stays).again().is_none(), "the program does not end");

        // each of them left the disk free and whole
        let vm = open().start().unwrap();
        assert_eq!(vm.run(["cat", "session"]).unwrap().text(), "kept\n");
        vm.stop().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore = "requires an embedded Pocketbox guest"]
    fn one_machine_stays_on_until_psconnector_closes() {
        // quit permanently stops all providers and the keeper. Give this test its own process
        // so it cannot stop a neighbouring test or take over its machines.
        const CHILD: &str = "PSCONNECTOR_TEST_QUIT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let thread = std::thread::current();
            let name = thread.name().expect("the test harness names its test threads");
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", name])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "shutdown test failed: {status}");
            assert!(!crate::agent::Stop::default().is_set());
            return;
        }
        // as if each AI had answered, the last one last
        for cli in PROGRAMS {
            let vm = Machine::plain().memory(256).cpus(1).start().unwrap();
            let done = vm.command(["true"]).spawn().unwrap();
            *cli.lock() = Some(Kept::new(vm, done));
            std::thread::sleep(Duration::from_millis(10));
        }
        look_after();
        std::thread::sleep(Duration::from_secs(3));
        let on = || PROGRAMS.map(|c| c.lock().is_some());
        assert_eq!(on(), [false, true]);
        crate::agent::quit(Duration::from_secs(10));
        assert_eq!(on(), [false, false]);
    }
}
