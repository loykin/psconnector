//! The notes disk: `games/<id>/` holds a game's notes as Markdown files, its pins and draft, and its chat. The
//! guest has no network and no folder of the host. [`crate::guide::shelf`] is the only caller.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use pocketbox::Machine;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One guest at a time on the disk
static LOCK: Mutex<()> = Mutex::new(());

/// A file of a game, by its path in the game's folder.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Saved {
    pub path: String,
    pub data: Vec<u8>,
    /// To the second
    pub modified: SystemTime,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Change {
    /// Everything of the game goes
    Wipe,
    Put(Saved),
    Remove(String),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Disk(PathBuf);

impl Disk {
    /// The player's disk, or the one a test names.
    pub fn standard() -> Self {
        Self(
            std::env::var_os("PSCONNECTOR_NOTES_DISK")
                .map(PathBuf::from)
                .unwrap_or_else(|| psconnector_protocol::settings::dir().join("agents/notes.qcow2")),
        )
    }

    #[cfg(test)]
    pub fn at(path: PathBuf) -> Self {
        Self(path)
    }

    /// Whether this build can open it.
    pub fn available() -> bool {
        static GUEST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *GUEST.get_or_init(|| pocketbox::guest_files().is_some())
    }

    /// A disk that is there but does not open is an error, never a reason to make another.
    fn run<T>(&self, start: pocketbox::machine::Start, task: impl FnOnce(&Machine) -> Result<T>) -> Result<T> {
        let vm = start.memory(256).cpus(1).start()?;
        let result = task(&vm);
        // what was written is safe only once the disk is closed
        vm.stop()?;
        result
    }

    pub fn load(&self, game: &str) -> Result<Vec<Saved>> {
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !self.0.try_exists()? {
            return Ok(Vec::new());
        }
        self.run(Machine::open(&self.0), |vm| {
            let out = command(
                vm,
                game,
                r#"
                if [ -d "games/$1" ]; then
                    cd "games/$1"
                    for f in notes/*.md notebook.json chat.json chats/*.json imported; do
                        [ -f "$f" ] && [ ! -L "$f" ] || continue
                        printf '%s %s ' "$(stat -c %Y "$f")" "$(printf %s "$f" | base64 -w 0)"
                        base64 -w 0 < "$f"
                        echo
                    done
                fi
                echo end
            "#,
                &[],
                Vec::new(),
            )?;
            let out = String::from_utf8(out)?;
            let lines = out.strip_suffix("end\n").context("The notes were not read to the end")?;
            lines.lines().map(parse).collect()
        })
    }

    /// Makes the changes in their order, each file whole or not at all, and reads every file back.
    pub fn save(&self, game: &str, changes: &[Change]) -> Result<()> {
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut start = Machine::open(&self.0);
        if !self.0.try_exists()? {
            if !changes.iter().any(|c| matches!(c, Change::Put(_))) {
                return Ok(());
            }
            std::fs::create_dir_all(self.0.parent().context("Missing disk folder")?)?;
            start = start.create(8 << 30)?;
        }
        self.run(start, |vm| {
            for change in changes {
                match change {
                    Change::Wipe => drop(command(vm, game, r#"rm -rf "games/$1""#, &[], Vec::new())?),
                    Change::Remove(path) => {
                        drop(command(vm, game, r#"rm -f "games/$1/$2""#, &[path], Vec::new())?);
                    }
                    Change::Put(f) => {
                        let seconds = f.modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs().to_string();
                        let read = command(
                            vm,
                            game,
                            r#"
                            umask 077
                            mkdir -p "games/$1/notes" "games/$1/chats"
                            cd "games/$1"
                            cat > .write
                            touch -d "@$3" .write
                            mv .write "$2"
                            cat "$2"
                        "#,
                            &[&f.path, &seconds],
                            f.data.clone(),
                        )?;
                        ensure!(read == f.data, "A note did not read back as written");
                    }
                }
            }
            drop(command(vm, game, "sync", &[], Vec::new())?);
            Ok(())
        })
    }
}

fn command(vm: &Machine, game: &str, script: &str, args: &[&str], input: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        !game.is_empty() && game.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')),
        "Not a game's name on the disk"
    );
    let out = vm
        .command(["sh", "-ec", script, "notes", game].into_iter().chain(args.iter().copied()))
        .input(input)
        .timeout(Duration::from_secs(30))
        .output()?;
    ensure!(out.code == 0, "The notes disk refused a change");
    Ok(out.stdout)
}

fn parse(line: &str) -> Result<Saved> {
    let mut parts = line.split(' ');
    let mut next = || parts.next().context("Unreadable list of notes");
    let modified = UNIX_EPOCH + Duration::from_secs(next()?.parse()?);
    let path = String::from_utf8(STANDARD.decode(next()?)?)?;
    Ok(Saved { path, data: STANDARD.decode(next()?)?, modified })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an embedded Pocketbox guest"]
    fn files_come_back_as_they_were_and_stay_with_their_game() -> Result<()> {
        let path = std::env::temp_dir().join(format!("ps-notes-{}.qcow2", std::process::id()));
        ensure!(!path.exists(), "Test disk already exists");
        let disk = Disk::at(path.clone());
        assert!(disk.load("test")?.is_empty());
        disk.save("test", &[Change::Remove("notes/none.md".into())])?;
        assert!(!path.exists(), "nothing to keep makes no disk");
        let file = |path: &str, text: &str| Saved {
            path: path.into(),
            data: text.into(),
            modified: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        };
        let a = file("notes/준비 '물' $(x).md", "# 준비\r\n\r\n- [ ] 확인\r\n");
        let b = file("notes/-rf.md", "");
        disk.save(
            "test",
            &[
                Change::Put(a.clone()),
                Change::Put(b.clone()),
                Change::Put(file("chat.json", "{}")),
                Change::Put(file("chats/3.json", "{}")),
            ],
        )?;
        let mut all = disk.load("test")?;
        all.sort_by(|x, y| x.path.cmp(&y.path));
        assert_eq!(all, vec![file("chat.json", "{}"), file("chats/3.json", "{}"), b.clone(), a.clone()]);
        assert!(disk.load("other")?.is_empty());
        disk.save(
            "test",
            &[Change::Remove(b.path), Change::Remove("chat.json".into()), Change::Remove("chats/3.json".into())],
        )?;
        assert_eq!(disk.load("test")?, vec![a]);
        disk.save("test", &[Change::Wipe])?;
        assert!(disk.load("test")?.is_empty());
        std::fs::remove_file(path)?;
        Ok(())
    }
}
