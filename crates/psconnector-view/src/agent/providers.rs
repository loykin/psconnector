//! The AIs there are. Nothing outside this folder names one. To add one, give it a folder with what only it does and
//! an entry here: a command line program implements [`Program`](super::cli::Program); one that is reached in another
//! way implements [`Ai`](super::ai::Ai) itself.
mod claude;
pub(super) mod codex;

use super::ai::Provider;
use super::cli::Cli;

static CODEX: Cli = Cli::new(&codex::Codex);
static CLAUDE: Cli = Cli::new(&claude::Claude);

pub(super) static ALL: [Provider; 2] = [Provider::new(&CODEX), Provider::new(&CLAUDE)];
/// Those that are programs, for what is tested of each
#[cfg(test)]
pub(super) static PROGRAMS: [&Cli; 2] = [&CODEX, &CLAUDE];
