//! addrbench: send the same real addresses to any geocoder and report how accurate and how fast
//! its answers are. Files in, files out; no database; the scorer never talks to a geocoder.

pub mod adapter;
pub mod answer;
pub mod batch;
pub mod cli;
pub mod corpus;
mod country;
pub mod disclosure;
pub mod export;
mod identity;
pub mod machine;
pub mod mock;
pub mod paths;
pub mod perf;
pub mod report;
pub mod row;
pub mod run;
pub mod sample;
pub mod score;
pub mod speed;
pub mod thresholds;
pub mod util;

pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run one parsed command line.
pub fn dispatch(cli: cli::Cli) -> anyhow::Result<()> {
    use cli::{AdapterCommand, Command};
    let data = paths::Data::new(cli.data.as_deref());
    // Commands that work on the data directory log their own time there (see `perf`).
    let log = match &cli.command {
        Command::Batches | Command::Adapter { .. } | Command::Mock(_) => None,
        _ => Some(data.root.join(paths::files::PERF)),
    };
    perf::command(log.as_deref(), || match &cli.command {
        Command::Fetch(a) => corpus::cmd_fetch(&data, a),
        Command::Sample(a) => sample::cmd(&data, a),
        Command::Batches => sample::cmd_batches(&data),
        Command::Run(a) => {
            let mut a = a.clone();
            a.target.batch = batch::or_standard(&data, &a.target.batch)?;
            run::cmd(&data, &a)
        }
        Command::Speed(a) => {
            anyhow::ensure!(!a.target.batch.is_empty(), "speed needs --name: the batch whose addresses it replays");
            speed::cmd(&data, a)
        }
        Command::Compare(a) => score::compare::cmd(&data, a),
        Command::Report(a) => {
            let mut a = a.clone();
            a.batch = batch::or_standard(&data, &a.batch)?;
            report::cmd(&data, &a)
        }
        Command::Export(a) => export::cmd(&data, a),
        Command::Adapter { command: AdapterCommand::Check { system } } => adapter::check::cmd_check(system),
        Command::Adapter { command: AdapterCommand::List } => adapter::check::cmd_list(),
        Command::Mock(a) => mock::cmd(&data, a),
    })
}
