//! Puts a program on its disk and keeps it up to date, without a new PsConnector. The guest downloads it from
//! its maker. A new version is checked and tried beside the one in use, and takes its place only then; the
//! sign-in and the sessions are elsewhere on the disk and stay.
use std::path::Path;
use std::time::{Duration, Instant};

use pocketbox::{Machine, Output};

use super::{Ai, Cli, Digest, File, PROGRAMS, Version, not_opened};
use crate::agent::Stop;

/// A disk's largest size; its file has only what is used.
const SIZE: u64 = 8 << 30;

/// Tells the player what happens
type Doing<'a> = &'a dyn Fn(String);

fn machine(cli: &Cli, disk: &Path) -> pocketbox::machine::Start {
    let start = Machine::open(disk).memory(2048).cpus(4);
    let start = start.allow_host("api.github.com");
    cli.program.release().hosts().iter().fold(start, |s, host| s.allow_host(*host))
}

pub(super) fn install(cli: &Cli, doing: Doing<'_>, stop: &Stop) -> Result<(String, bool), String> {
    let _one = cli.lock_free();
    stop.check()?;
    let disk = cli.disk();
    if disk.try_exists().map_err(|e| e.to_string())? {
        return on(machine(cli, &disk), cli, doing, stop);
    }
    // a disk is there only once its program works
    let new = disk.with_extension("qcow2.new");
    let folder = disk.parent().ok_or("Missing disk folder")?;
    std::fs::create_dir_all(folder).map_err(|e| format!("Cannot make the disk: {e}"))?;
    if new.exists() {
        std::fs::remove_file(&new).map_err(|e| format!("Cannot make the disk: {e}"))?;
    }
    let made = Machine::open(&new).create(SIZE).map_err(|e| format!("Cannot make the disk: {e}")).and_then(|_| {
        let done = on(machine(cli, &new), cli, doing, stop)?;
        std::fs::rename(&new, &disk).map_err(|e| format!("Cannot make the disk: {e}"))?;
        Ok(done)
    });
    if made.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    made
}

fn on(start: pocketbox::machine::Start, cli: &Cli, doing: Doing<'_>, stop: &Stop) -> Result<(String, bool), String> {
    let vm = start.start().map_err(|e| not_opened(&e))?;
    let result = update(&vm, cli, doing, stop);
    vm.stop().map_err(|_| "Cannot close the agent disk.")?;
    result
}

fn update(vm: &Machine, cli: &Cli, doing: Doing<'_>, stop: &Stop) -> Result<(String, bool), String> {
    let name = cli.name();
    doing("Looking for the newest version…".into());
    let there = cli.version(vm);
    let new = latest(vm, cli, stop)?;
    if there.as_deref() == Some(&new.number) {
        return Ok((new.number, false));
    }
    let folder = format!("{PROGRAMS}/{}", new.number);
    root(vm, stop, r#"rm -rf "$1"; mkdir -p "$1""#, &[&folder], |_| {})?;
    let mut before = 0;
    for file in &new.files {
        before += download(vm, stop, file, &folder, |mb| {
            doing(format!("Downloading {name} {}… {} MB", new.number, before + mb))
        })?;
    }
    doing(format!("Installing {name} {}…", new.number));
    let packages = cli.program.release().packages();
    if !packages.is_empty() {
        root(vm, stop, r#"apk info -e "$@" >/dev/null || apk add "$@""#, packages, |_| {})?;
    }
    // it has to run here before it takes the place of one that does
    let program = format!("{folder}/{}", cli.program.program());
    let out = vm.command([program.as_str(), "--version"]).timeout(Duration::from_secs(30)).output();
    if !out.is_ok_and(|o| o.code == 0 && o.text().contains(&new.number)) {
        let _ = root(vm, stop, r#"rm -rf "$1""#, &[&folder], |_| {});
        return Err(format!("{name} {} does not run here. The version before stays.", new.number));
    }
    let switch = r#"
        cd "$1"
        old="$(readlink current || true)"
        ln -sfn "$2" next
        mv -T next current
        for v in *; do
            case "$v" in current|"$2"|"$old") ;; *) rm -rf "$v" ;; esac
        done
        sync
    "#;
    root(vm, stop, switch, &[PROGRAMS, &new.number], |_| {})?;
    match cli.version(vm) {
        Some(v) if v == new.number => Ok((v, true)),
        _ => Err(format!("{name} {} was not installed. Try again.", new.number)),
    }
}

fn latest(vm: &Machine, cli: &Cli, stop: &Stop) -> Result<Version, String> {
    let failed = format!("Cannot reach the downloads of {}. Check the network and try again.", cli.name());
    let release = cli.program.release();
    let out = root(vm, stop, r#"wget -q -T 15 -O - "$1""#, &[release.latest()], |_| {});
    let out = out.map_err(|e| if stop.is_set() { e } else { failed })?;
    // the number names a folder
    let plain = |v: &Version| {
        let number = &v.number;
        number.starts_with(|c: char| c.is_ascii_digit())
            && number.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    };
    let version = release.read(&out.text()).filter(plain);
    version.ok_or_else(|| format!("The downloads of {} changed. Update PsConnector.", cli.name()))
}

fn download(vm: &Machine, stop: &Stop, file: &File, folder: &str, progress: impl Fn(u64)) -> Result<u64, String> {
    let archive = format!("{folder}/{}.tar.gz", file.name);
    let size = || {
        let out = vm.command(["stat", "-c", "%s", &archive]).timeout(Duration::from_secs(5)).output();
        out.ok().and_then(|o| o.text().trim().parse::<u64>().ok()).unwrap_or(0) >> 20
    };
    let get = r#"wget -q -T 30 -O "$1" "$2""#;
    root(vm, stop, get, &[&archive, &file.url], |_| progress(size()))
        .map_err(|e| if stop.is_set() { e } else { "The download stopped. Check the network and try again.".into() })?;
    let (tool, want) = match &file.digest {
        Digest::Sha256(hex) => ("sha256sum", hex),
        Digest::Sha512(hex) => ("sha512sum", hex),
    };
    let sum = root(vm, stop, r#""$1" "$2""#, &[tool, &archive], |_| {})?.text();
    if sum.split_whitespace().next() != Some(want) {
        return Err("The download is not what its maker published. Nothing was installed.".into());
    }
    let mb = size();
    let unpack = r#"
        cd "$1"
        mkdir unpacked
        tar -xzf "$2" -C unpacked "$3"
        mv "unpacked/$3" "$4"
        chown root:root "$4"
        chmod 755 "$4"
        rm -r unpacked "$2"
    "#;
    root(vm, stop, unpack, &[folder, &archive, file.member, file.name], |_| {})?;
    Ok(mb)
}

/// Runs a script as the guest's root until it ends or is stopped; `meanwhile` is called about twice a second.
fn root(
    vm: &Machine,
    stop: &Stop,
    script: &str,
    args: &[&str],
    meanwhile: impl Fn(&Machine),
) -> Result<Output, String> {
    let failed = "The installation did not work. Try again.";
    let command = ["sh", "-ec", script, "install"].into_iter().chain(args.iter().copied());
    let process = vm.command(command).user("root").spawn().map_err(|_| failed)?;
    let start = Instant::now();
    loop {
        if stop.is_set() || start.elapsed() > Duration::from_secs(1800) {
            process.kill();
            stop.check()?;
            return Err(failed.into());
        }
        match process.wait_timeout(Duration::from_millis(500)) {
            Ok(None) => meanwhile(vm),
            Ok(Some(out)) if out.code == 0 => return Ok(out),
            Ok(Some(out)) => {
                log::warn!("installing an AI failed: {}", out.errors().chars().take(500).collect::<String>());
                return Err(failed.into());
            }
            Err(_) => return Err(failed.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::cli::tests::cli;
    use crate::agent::install::{Event, Job};
    use crate::agent::{Access, Provider};

    /// Downloads for real, about 150 MB, to the disk named for the test, which must not be there yet.
    #[test]
    #[ignore = "starts downloading a CLI to a disk named for the test"]
    fn a_cancelled_installation_leaves_nothing() {
        let provider = cli();
        let disk = provider.disk();
        assert!(disk.starts_with(std::env::current_dir().unwrap().join("../../.working").canonicalize().unwrap()));
        assert!(!disk.exists());
        for seconds in [1, 2, 4, 7] {
            let job = Job::start(Provider::new(provider));
            std::thread::sleep(Duration::from_secs(seconds));
            let doing = job.events.try_iter().last();
            drop(job);
            let start = Instant::now();
            while !provider.is_idle() {
                std::thread::sleep(Duration::from_millis(50));
            }
            let doing = if let Some(Event::Doing(text)) = doing { text } else { String::new() };
            eprintln!("after {seconds} s ({doing}) cancelled in {:?}", start.elapsed());
            assert!(!disk.exists() && !disk.with_extension("qcow2.new").exists());
        }
    }

    /// On a copy of a disk with an account: an older version there is replaced.
    #[test]
    #[ignore = "downloads a CLI to a copy of a signed-in disk"]
    fn an_update_keeps_the_sign_in() {
        let provider = cli();
        let disk = provider.disk();
        assert!(disk.starts_with(std::env::current_dir().unwrap().join("../../.working").canonicalize().unwrap()));
        let vm = Machine::open(&disk).start().unwrap();
        let before = provider.account(&vm).unwrap();
        assert!(before.is_some());
        let old = r#"mkdir -p "$1/0.0.1"; printf '#!/bin/sh\necho 0.0.1\n' > "$1/0.0.1/$2"; chmod 755 "$1/0.0.1/$2"; ln -s 0.0.1 "$1/current""#;
        root(&vm, &Stop::default(), old, &[PROGRAMS, provider.program.program()], |_| {}).unwrap();
        assert_eq!(provider.version(&vm).as_deref(), Some("0.0.1"));
        vm.stop().unwrap();
        assert!(install(provider, &|_| {}, &Stop::default()).unwrap().1);
        let access = provider.open("Test").unwrap().access;
        assert_eq!(access, Access::Ready(before.unwrap()));
    }

    #[test]
    #[ignore = "downloads a CLI to a disk named for the test"]
    fn an_empty_disk_gets_the_newest_version_once() {
        let provider = cli();
        let disk = provider.disk();
        assert!(disk.starts_with(std::env::current_dir().unwrap().join("../../.working").canonicalize().unwrap()));
        assert!(!disk.exists());
        let run = || {
            let job = Job::start(Provider::new(provider));
            loop {
                match job.events.recv_timeout(Duration::from_secs(600)).unwrap() {
                    Event::Doing(text) => eprintln!("{text}"),
                    Event::Removed(_) => unreachable!("nothing is removed here"),
                    Event::Done(result) => return result,
                }
            }
        };
        let (version, new) = run().unwrap();
        assert!(new && disk.exists());
        assert_eq!(run(), Ok((version, false)));
        // an older one is replaced, and stays beside the new one
        let vm = Machine::open(&disk).start().unwrap();
        let stop = Stop::default();
        let old = r#"cd "$1"; v="$(readlink current)"; mv "$v" 0.0.1; printf '#!/bin/sh\necho 0.0.1\n' > "0.0.1/$2"; ln -sfn 0.0.1 current; mkdir 0.0.0"#;
        root(&vm, &stop, old, &[PROGRAMS, provider.program.program()], |_| {}).unwrap();
        vm.stop().unwrap();
        assert!(run().unwrap().1);
        let vm = Machine::open(&disk).start().unwrap();
        let left = root(&vm, &stop, r#"ls "$1""#, &[PROGRAMS], |_| {}).unwrap().text();
        vm.stop().unwrap();
        assert!(left.contains("0.0.1") && !left.contains("0.0.0"), "{left}");
    }
}
