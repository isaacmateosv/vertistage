//! Small commands: `info`, `probe`, `devices`, `resolver`, `profile`, `models`.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use serde::Serialize;
use vertistage_core::build_info::{BUILD_INFO, BuildInfo, VERSION_LINE};
use vertistage_core::detect::ExecutionProvider;
use vertistage_core::media::UrlKind;
use vertistage_core::media::ffmpeg::MediaInput;
use vertistage_core::profile::{PROFILE_SUFFIX, Profile, profile_json_schema};
use vertistage_core::source::devices::list_capture_devices;
use vertistage_outputs::OutputKind;

use crate::context::{CliInput, Context, hms, preset_by_name};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HostInfo {
    build: BuildInfo,
    os: &'static str,
    arch: &'static str,
    preferred_output: OutputKind,
    supported_outputs: Vec<OutputKind>,
    execution_providers: Vec<ExecutionProvider>,
    ffmpeg: Option<String>,
    yt_dlp: Option<String>,
    data_dir: PathBuf,
}

pub fn info(ctx: &Context, json: bool) -> Result<()> {
    let tools = ctx.tools().ok();
    let info = HostInfo {
        build: BUILD_INFO,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        preferred_output: OutputKind::preferred_for_host(),
        supported_outputs: OutputKind::ALL
            .into_iter()
            .filter(|k| k.platform_supported())
            .collect(),
        execution_providers: ExecutionProvider::available(),
        ffmpeg: tools.as_ref().and_then(|t| t.version().ok()),
        yt_dlp: ctx.ytdlp(None).and_then(|y| y.version().ok()),
        data_dir: ctx.paths.data.clone(),
    };
    let mut out = std::io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, &info)?;
        writeln!(out)?;
    } else {
        let names = |kinds: &[OutputKind]| {
            kinds
                .iter()
                .map(|k| k.display_name())
                .collect::<Vec<_>>()
                .join(", ")
        };
        writeln!(out, "VertiStage {VERSION_LINE}")?;
        writeln!(out, "host            {} / {}", info.os, info.arch)?;
        writeln!(
            out,
            "obs output      {}",
            info.preferred_output.display_name()
        )?;
        writeln!(out, "output sinks    {}", names(&info.supported_outputs))?;
        writeln!(
            out,
            "ai providers    {}",
            info.execution_providers
                .iter()
                .map(|p| p.label())
                .collect::<Vec<_>>()
                .join(", ")
        )?;
        writeln!(
            out,
            "ffmpeg          {}",
            info.ffmpeg.as_deref().unwrap_or("not found")
        )?;
        writeln!(
            out,
            "yt-dlp          {}",
            info.yt_dlp
                .as_deref()
                .unwrap_or("not installed (vertistage-cli resolver install)")
        )?;
        writeln!(out, "data            {}", info.data_dir.display())?;
    }
    Ok(())
}

pub fn probe(ctx: &Context, input: &str, json: bool) -> Result<()> {
    let tools = ctx.tools()?;
    let parsed = CliInput::parse(input)?;
    if let CliInput::Url(url) = &parsed
        && url.kind() == UrlKind::Page
    {
        let ytdlp = ctx
            .ytdlp(Some(&tools))
            .context("yt-dlp is needed for online links; run `vertistage-cli resolver install`")?;
        let media = ytdlp.probe(url)?;
        if json {
            println!("{}", serde_json::to_string_pretty(&media)?);
        } else {
            println!(
                "{}{}",
                media.title,
                if media.is_live { "  [LIVE]" } else { "" }
            );
            println!("  source    {} ({})", media.extractor, url.redacted());
            if let Some(d) = media.duration_sec {
                println!("  duration  {}", hms(d));
            }
            println!(
                "  qualities {}",
                media
                    .qualities
                    .iter()
                    .map(|q| q.label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        return Ok(());
    }
    let media_input = match parsed {
        CliInput::File(path) => MediaInput::file(&path)?,
        CliInput::Url(url) => MediaInput::Url(url),
        CliInput::Camera(_) => {
            bail!("probe works on files and URLs; list cameras with `vertistage-cli devices`")
        }
    };
    let info = tools.probe(&media_input)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        println!("{}", media_input.describe());
        println!(
            "  video     {}×{} {:.3} fps ({})",
            info.width, info.height, info.fps, info.video_codec
        );
        println!(
            "  audio     {}",
            info.audio_codec.as_deref().unwrap_or("none")
        );
        if let Some(d) = info.duration_sec {
            println!("  duration  {}", hms(d));
        }
    }
    Ok(())
}

pub fn devices(ctx: &Context, json: bool) -> Result<()> {
    let tools = ctx.tools().ok();
    let devices = list_capture_devices(tools.as_ref());
    if json {
        println!("{}", serde_json::to_string_pretty(&devices)?);
    } else if devices.is_empty() {
        println!("No capture devices found.");
    } else {
        for device in devices {
            println!("camera:{:<34} {}", device.id, device.name);
        }
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
pub enum ResolverCommand {
    /// Show which yt-dlp is used.
    Status,
    /// Install or update the managed yt-dlp (SHA-256 verified).
    Install,
}

pub fn resolver(ctx: &Context, command: &ResolverCommand) -> Result<()> {
    match command {
        ResolverCommand::Status => match ctx.ytdlp(None) {
            Some(ytdlp) => println!(
                "yt-dlp {} at {}",
                ytdlp.version().unwrap_or_else(|_| String::from("?")),
                ytdlp.binary().display()
            ),
            None => println!("yt-dlp is not installed; run `vertistage-cli resolver install`"),
        },
        ResolverCommand::Install => {
            let installer = ctx.installer();
            eprintln!("Downloading the latest yt-dlp release…");
            let path = installer.install_latest(&ctx.stop, |_| {})?;
            let version = vertistage_core::media::ytdlp::YtDlp::new(path.clone())
                .version()
                .unwrap_or_default();
            println!("Installed yt-dlp {version} at {}", path.display());
        }
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Write a new profile (optionally from a preset).
    Init {
        #[arg(long)]
        preset: Option<String>,
        /// Output file (default: `<Name>.vertistage.json`).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Validate a profile file.
    Validate { file: PathBuf },
    /// Print the profile JSON Schema.
    Schema,
}

pub fn profile(command: &ProfileCommand) -> Result<()> {
    match command {
        ProfileCommand::Init { preset, out } => {
            let profile = match preset {
                Some(name) => preset_by_name(name)?.profile(),
                None => Profile::default(),
            };
            let path = out.clone().unwrap_or_else(|| {
                PathBuf::from(format!(
                    "{}{PROFILE_SUFFIX}",
                    profile.name.replace([' ', '/'], "_")
                ))
            });
            if path.exists() {
                bail!("{} already exists", path.display());
            }
            profile.save(&path)?;
            println!("Wrote {}", path.display());
        }
        ProfileCommand::Validate { file } => {
            let profile = Profile::load(file)?;
            let size = profile.output_size();
            println!(
                "{}: valid ({} → {}×{})",
                file.display(),
                profile.aspect.label(),
                size.width,
                size.height
            );
        }
        ProfileCommand::Schema => {
            println!("{}", serde_json::to_string_pretty(&profile_json_schema())?)
        }
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// List installed models.
    List,
    /// Copy an `.onnx` model into the model store.
    Import { file: PathBuf },
    /// Download a model listed in the model manifest.
    Fetch { id: String },
}

pub fn models(ctx: &Context, command: &ModelsCommand) -> Result<()> {
    let store = ctx.models()?;
    match command {
        ModelsCommand::List => {
            let installed = store.installed()?;
            if installed.is_empty() {
                println!("No models installed in {}", store.dir().display());
            }
            for model in installed {
                println!(
                    "{:<20} {:>8.1} MB  {}",
                    model.id,
                    model.bytes as f64 / 1_048_576.0,
                    model.path.display()
                );
            }
        }
        ModelsCommand::Import { file } => println!("Imported {}", store.import(file)?.display()),
        ModelsCommand::Fetch { id } => {
            let path = store.fetch(id, &AtomicBool::new(false), |_| {})?;
            println!("Downloaded and verified {}", path.display());
        }
    }
    Ok(())
}
