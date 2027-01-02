//! What is installed for macros that run in Pocketbox: Python and what their `macro.json` says they need, on one disk
//! that has nothing of the player's. Only what is listed here can be installed, each time from Alpine's servers.
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use pocketbox::{ErrorKind, Machine, Output};

/// The disk's largest size; its file has only what is used.
const SIZE: u64 = 8 << 30;
/// In the guest: the names of the parts that are installed, each tried before it is written here
const INSTALLED: &str = "/etc/psconnector-parts";
const SERVER: &str = "dl-cdn.alpinelinux.org";

/// Who waits for a machine or a script.
#[derive(Clone, Copy)]
pub(super) struct Host<'a> {
    /// Whether to give up
    pub stop: &'a (dyn Fn() -> bool + Sync),
    /// Takes a line on what is done now
    pub say: &'a (dyn Fn(&str) + Sync),
}

/// Something a macro can need.
#[derive(Debug, PartialEq)]
pub(super) struct Part {
    pub name: &'static str,
    packages: &'static [&'static str],
    /// Succeeds in the guest if it works
    works: &'static str,
    /// The language it makes Tesseract read
    pub language: Option<&'static str>,
}

const fn part(name: &'static str, packages: &'static [&'static str], works: &'static str) -> Part {
    Part { name, packages, works, language: None }
}

const fn language(name: &'static str, code: &'static str, packages: &'static [&'static str]) -> Part {
    let works = "echo | tesseract --list-langs >/dev/null";
    Part { name, packages, works, language: Some(code) }
}

/// Every macro has the first one. Each language has its own name, so that a macro reads the same on every computer.
pub(super) static PARTS: [Part; 14] = [
    part("python", &["python3", "py3-numpy", "py3-pillow"], "python3 -c 'import numpy, PIL.Image'"),
    part("opencv", &["py3-opencv"], "python3 -c 'import cv2'"),
    language("text", "eng", &["tesseract-ocr", "tesseract-ocr-data-eng"]),
    language("text-chi-sim", "chi_sim", &["tesseract-ocr", "tesseract-ocr-data-chi_sim"]),
    language("text-chi-tra", "chi_tra", &["tesseract-ocr", "tesseract-ocr-data-chi_tra"]),
    language("text-deu", "deu", &["tesseract-ocr", "tesseract-ocr-data-deu"]),
    language("text-fra", "fra", &["tesseract-ocr", "tesseract-ocr-data-fra"]),
    language("text-ita", "ita", &["tesseract-ocr", "tesseract-ocr-data-ita"]),
    language("text-jpn", "jpn", &["tesseract-ocr", "tesseract-ocr-data-jpn"]),
    language("text-kor", "kor", &["tesseract-ocr", "tesseract-ocr-data-kor"]),
    language("text-pol", "pol", &["tesseract-ocr", "tesseract-ocr-data-pol"]),
    language("text-por", "por", &["tesseract-ocr", "tesseract-ocr-data-por"]),
    language("text-rus", "rus", &["tesseract-ocr", "tesseract-ocr-data-rus"]),
    language("text-spa", "spa", &["tesseract-ocr", "tesseract-ocr-data-spa"]),
];

/// The parts of these names, with Python.
pub(super) fn named(names: &[String]) -> Result<Vec<&'static Part>> {
    let mut all = vec![&PARTS[0]];
    for name in names {
        let found = PARTS.iter().find(|p| p.name == name);
        let known = || PARTS.iter().map(|p| p.name).collect::<Vec<_>>().join(", ");
        let found = found.with_context(|| format!("\"needs\" has {name}, which is none of {}", known()))?;
        if !all.contains(&found) {
            all.push(found);
        }
    }
    Ok(all)
}

fn disk() -> PathBuf {
    let folder = if cfg!(test) { "/no-disk-for-tests".into() } else { psconnector_protocol::settings::dir() };
    std::env::var_os("PSCONNECTOR_PYTHON_DISK").map(Into::into).unwrap_or_else(|| folder.join("agents/python.qcow2"))
}

/// A machine that has the parts `needed`; what is missing is installed first. Nothing in it stays, and it reaches no
/// other computer. `port` of it can be dialled.
pub(super) fn machine(needed: &[&'static Part], port: u16, host: Host) -> Result<Machine> {
    machine_on(&disk(), needed, port, host)
}

fn machine_on(disk: &Path, needed: &[&'static Part], port: u16, host: Host) -> Result<Machine> {
    let start = || Machine::open(disk).temporary().memory(512).cpus(2).publish(port).start();
    let mut anew = !disk.exists();
    if !anew {
        match start() {
            Ok(vm) => {
                if missing(&vm, needed)?.is_empty() {
                    return Ok(vm);
                }
                vm.stop()?;
            }
            Err(e) if e.kind() == ErrorKind::Busy => bail!("another program is using {}", disk.display()),
            // it has nothing that cannot be had again
            Err(e) => {
                (host.say)(&format!("the disk for macros does not start ({e}): making a new one"));
                anew = true;
            }
        }
    }
    install(disk, needed, anew, host)?;
    let vm = start().map_err(|e| anyhow!("Pocketbox does not start: {e}"))?;
    ensure!(missing(&vm, needed)?.is_empty(), "what the macro needs is not on its disk after installing");
    Ok(vm)
}

fn missing(vm: &Machine, needed: &[&'static Part]) -> Result<Vec<&'static Part>> {
    let out = vm.command(["sh", "-c", &format!("cat {INSTALLED} 2>/dev/null; true")]).timeout(Duration::from_secs(10));
    let there = out.output()?.text();
    Ok(needed.iter().filter(|p| !there.lines().any(|l| l == p.name)).copied().collect())
}

/// Installs on a copy beside the disk, which takes its place once all of it was tried: a macro that runs is not
/// disturbed, and what fails or is stopped changes nothing.
fn install(disk: &Path, needed: &[&'static Part], anew: bool, host: Host) -> Result<()> {
    let folder = disk.parent().context("the disk has no folder")?;
    std::fs::create_dir_all(folder)?;
    // another macro may be installing
    let lock = File::options().create(true).truncate(false).write(true).open(disk.with_extension("lock"))?;
    while lock.try_lock().is_err() {
        ensure!(!(host.stop)(), "stopped");
        std::thread::sleep(Duration::from_millis(200));
    }
    let new = disk.with_extension("qcow2.new");
    if new.exists() {
        std::fs::remove_file(&new)?;
    }
    let result = (|| {
        if anew {
            Machine::open(&new).create(SIZE).map(drop)?;
        } else {
            std::fs::copy(disk, &new)?;
        }
        let vm = Machine::open(&new).memory(1024).cpus(4).allow_host(SERVER).start();
        let vm = vm.map_err(|e| anyhow!("Pocketbox does not start: {e}"))?;
        let versions = add(&vm, &missing(&vm, needed)?, host);
        vm.stop()?;
        let versions = versions?;
        std::fs::rename(&new, disk).context("the disk is in use: stop the other macro and try again")?;
        // to compare two computers by; the macro does not wait for it
        let _ = std::fs::write(disk.with_extension("txt"), versions);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

/// Installs and tries each part. Returns the versions of all that is there then.
fn add(vm: &Machine, parts: &[&'static Part], host: Host) -> Result<String> {
    for p in parts {
        (host.say)(&format!("installing {} (once)", p.name));
        // what is not Linux itself is in the other half of Alpine's packages
        let get = format!(
            "r=$(cut -d. -f1,2 /etc/alpine-release)\napk add -X https://{SERVER}/alpine/v$r/community \"$@\" >&2"
        );
        let out = root(vm, &get, p.packages, host)?;
        ensure!(out.code == 0, "cannot install {}: {}", p.name, last_line(&out));
        let out = root(vm, p.works, &[], host)?;
        ensure!(out.code == 0, "{} was installed and does not work: {}", p.name, last_line(&out));
        ensure!(
            root(vm, &format!("echo \"$1\" >> {INSTALLED}"), &[p.name], host)?.code == 0,
            "cannot write to the disk"
        );
    }
    Ok(root(vm, "apk list -I 2>/dev/null | cut -d' ' -f1 | sort; sync", &[], host)?.text())
}

fn last_line(out: &Output) -> String {
    out.errors().lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no reason given").trim().to_owned()
}

/// Runs a shell script as root, and ends it with the macro.
fn root(vm: &Machine, script: &str, args: &[&str], host: Host) -> Result<Output> {
    let command = ["sh", "-ec", script, "macro"].into_iter().chain(args.iter().copied());
    let process = vm.command(command).user("root").spawn()?;
    loop {
        if let Some(out) = process.wait_timeout(Duration::from_millis(100))? {
            return Ok(out);
        }
        if (host.stop)() {
            process.kill();
            bail!("stopped");
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::macros) const ALONE: Host = Host { stop: &|| false, say: &|line| println!("{line}") };

    /// A disk for live tests, which is in the folder for working files.
    pub(in crate::macros) fn test_disk() -> PathBuf {
        let disk = disk();
        let work = std::env::current_dir().unwrap().join("../../.working").canonicalize().unwrap();
        assert!(disk.starts_with(work), "name a disk in .working with PSCONNECTOR_PYTHON_DISK");
        disk
    }

    #[test]
    fn a_macro_gets_what_is_listed_and_nothing_else() {
        let names = |l: &[&str]| named(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let got = names(&["text-kor", "python", "text-kor"]).unwrap();
        assert_eq!(got.iter().map(|p| p.name).collect::<Vec<_>>(), ["python", "text-kor"]);
        for bad in ["curl", "py3-opencv", "--allow-untrusted", ""] {
            assert!(names(&[bad]).is_err(), "{bad}");
        }
    }

    /// Each part is there under its name in Alpine and works. Half a gigabyte.
    #[test]
    #[ignore = "downloads packages to a disk named for the test"]
    fn every_part_installs() {
        let disk = test_disk().with_extension("all.qcow2");
        let _ = std::fs::remove_file(&disk);
        let all: Vec<_> = PARTS.iter().collect();
        let vm = machine_on(&disk, &all[..1], 9876, ALONE).unwrap();
        // the disk is exchanged under one that runs, and a second time nothing is installed
        drop(machine_on(&disk, &all, 9876, ALONE).unwrap());
        assert_eq!(vm.command(["python3", "-c", "print(6*7)"]).output().unwrap().text().trim(), "42");
        vm.stop().unwrap();
        let before = std::fs::metadata(&disk).unwrap().modified().unwrap();
        let vm = machine_on(&disk, &all, 9876, ALONE).unwrap();
        assert_eq!(std::fs::metadata(&disk).unwrap().modified().unwrap(), before);
        let out = vm.command(["tesseract", "--list-langs"]).output().unwrap().text();
        for code in PARTS.iter().filter_map(|p| p.language) {
            assert!(out.lines().any(|l| l == code), "{code}: {out}");
        }
        vm.stop().unwrap();
        // one that is no disk is made anew
        std::fs::write(&disk, "broken").unwrap();
        machine_on(&disk, &all[..1], 9876, ALONE).unwrap().stop().unwrap();
        for end in ["qcow2", "lock", "txt"] {
            std::fs::remove_file(disk.with_extension(end)).unwrap();
        }
    }
}
