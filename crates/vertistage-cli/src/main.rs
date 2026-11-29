//! `vertistage-cli` — headless VertiStage: live reframing of cameras and streams, export of
//! files and online clips, and overnight batch queues.

#![forbid(unsafe_code)]

mod cmd_batch;
mod cmd_run;
mod cmd_tools;
mod context;
mod sinks;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;
use vertistage_core::build_info::VERSION_LINE;

use crate::cmd_batch::BatchArgs;
use crate::cmd_run::RunArgs;
use crate::cmd_tools::{ModelsCommand, ProfileCommand, ResolverCommand};
use crate::context::Context;

#[derive(Debug, Parser)]
#[command(
    name = "vertistage-cli",
    version = VERSION_LINE,
    about = "Headless VertiStage: AI vertical reframing for live sources, files and batch queues."
)]
struct Cli {
    /// More logging (-v info, -vv debug); `VERTISTAGE_LOG` overrides.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,
    /// Use this directory for models, tools and caches instead of the per-user default.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print build provenance, available tools, AI providers and output sinks.
    Info {
        #[arg(long)]
        json: bool,
    },
    /// Reframe one input: export a file / online clip, or run a live source.
    Run(Box<RunArgs>),
    /// Run a batch queue from a manifest or a URL list.
    Batch(Box<BatchArgs>),
    /// Show the properties of a file or URL.
    Probe {
        input: String,
        #[arg(long)]
        json: bool,
    },
    /// List cameras, capture cards and virtual cameras.
    Devices {
        #[arg(long)]
        json: bool,
    },
    /// Manage the yt-dlp online link resolver.
    Resolver {
        #[command(subcommand)]
        command: ResolverCommand,
    },
    /// Create, validate or describe `.vertistage.json` profiles.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// Manage ONNX detector models.
    Models {
        #[command(subcommand)]
        command: ModelsCommand,
    },
}

fn init_logging(verbose: u8) {
    let default = match verbose {
        0 => "warn",
        1 => "info",
        _ => "debug",
    };
    let filter =
        EnvFilter::try_from_env("VERTISTAGE_LOG").unwrap_or_else(|_| EnvFilter::new(default));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_logging(cli.verbose);
    let result = Context::new(cli.data_dir.clone()).and_then(|ctx| match &cli.command {
        Command::Info { json } => cmd_tools::info(&ctx, *json),
        Command::Run(args) => cmd_run::run(&ctx, args),
        Command::Batch(args) => cmd_batch::run(&ctx, args),
        Command::Probe { input, json } => cmd_tools::probe(&ctx, input, *json),
        Command::Devices { json } => cmd_tools::devices(&ctx, *json),
        Command::Resolver { command } => cmd_tools::resolver(&ctx, command),
        Command::Profile { command } => cmd_tools::profile(command),
        Command::Models { command } => cmd_tools::models(&ctx, command),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if is_broken_pipe(&err) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("vertistage-cli: {err:#}");
            ExitCode::FAILURE
        }
    }
}

/// `vertistage-cli info | head` closing the pipe early is not an error.
fn is_broken_pipe(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
    })
}
