//! `vertistage-cli batch`: headless batch queues from a manifest or a URL list.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use clap::Args;
use vertistage_core::batch::{
    BatchEngine, BatchEvent, BatchRuntime, ItemState, Manifest, ProfileRef, QueueDocument,
    parse_url_list,
};

use crate::context::{Context, hms};

#[derive(Debug, Args)]
pub struct BatchArgs {
    /// JSON batch manifest.
    #[arg(long, conflicts_with = "urls")]
    pub manifest: Option<PathBuf>,
    /// Text file with one `URL [START [END]]` per line.
    #[arg(long)]
    pub urls: Option<PathBuf>,
    /// Default profile for every item (`.vertistage.json`).
    #[arg(long)]
    pub profile: Option<PathBuf>,
    /// Output directory (overrides the manifest's).
    #[arg(long)]
    pub output_dir: Option<PathBuf>,
    /// Queue state file (default: `<output-dir>/.vertistage-queue.json`).
    #[arg(long)]
    pub queue: Option<PathBuf>,
    /// Resume an interrupted queue instead of starting over.
    #[arg(long)]
    pub resume: bool,
    /// Concurrent exports (1–4).
    #[arg(long)]
    pub workers: Option<u8>,
    /// Retries for transient network failures.
    #[arg(long)]
    pub retries: Option<u32>,
    /// Do not download the next online item while the current one encodes.
    #[arg(long)]
    pub no_prefetch: bool,
    /// Output name template, e.g. `{index:02}_{title}_{aspect}.mp4`.
    #[arg(long)]
    pub template: Option<String>,
    /// Also export a debug-overlay video per item.
    #[arg(long)]
    pub debug_overlay: bool,
    /// Let the computer sleep while the queue runs.
    #[arg(long)]
    pub allow_sleep: bool,
    /// Print the final report as JSON.
    #[arg(long)]
    pub json: bool,
}

pub fn run(ctx: &Context, args: &BatchArgs) -> Result<()> {
    let tools = ctx.tools()?;
    let base_dir = args
        .manifest
        .as_deref()
        .or(args.urls.as_deref())
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(
            || std::env::current_dir().unwrap_or_default(),
            Path::to_path_buf,
        );
    let runtime = BatchRuntime {
        ytdlp: ctx.ytdlp(Some(&tools)),
        tools,
        cache: ctx.cache()?,
        models: ctx.models()?,
        base_dir,
    };
    let profile = args.profile.clone().map(ProfileRef::Path);

    let manifest = match &args.manifest {
        Some(path) => Some(Manifest::from_json(
            &std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?,
        )?),
        None => None,
    };
    let output_dir = args
        .output_dir
        .clone()
        .or_else(|| manifest.as_ref().and_then(|m| m.output_dir.clone()))
        .ok_or_else(|| anyhow!("give --output-dir (or `outputDir` in the manifest)"))?;
    let queue_path = args
        .queue
        .clone()
        .unwrap_or_else(|| output_dir.join(".vertistage-queue.json"));

    let engine = if args.resume && queue_path.is_file() {
        let engine = BatchEngine::open(queue_path, output_dir, runtime)?;
        let resumed = engine.resume_interrupted()?;
        eprintln!("Resuming queue ({resumed} interrupted item(s) restarted).");
        engine
    } else {
        let mut doc = if let Some(manifest) = manifest {
            manifest.into_queue(Some(output_dir), profile)?
        } else if let Some(path) = &args.urls {
            let mut doc = QueueDocument::new(output_dir);
            doc.items = parse_url_list(
                &std::fs::read_to_string(path)
                    .with_context(|| format!("cannot read {}", path.display()))?,
            )?;
            doc.default_profile = profile;
            doc
        } else {
            bail!("give --manifest, --urls, or --resume with an existing queue");
        };
        if let Some(workers) = args.workers {
            doc.settings.max_workers = workers;
        }
        if let Some(retries) = args.retries {
            doc.settings.retries = retries;
        }
        if let Some(template) = &args.template {
            doc.settings.template.clone_from(template);
        }
        doc.settings.prefetch &= !args.no_prefetch;
        doc.settings.debug_overlay |= args.debug_overlay;
        doc.settings.keep_awake &= !args.allow_sleep;
        if doc.items.is_empty() {
            bail!("the queue is empty");
        }
        BatchEngine::create(queue_path, doc, runtime)?
    };

    let total = engine.snapshot().items.len();
    eprintln!(
        "Batch: {total} item(s) → {}",
        engine.snapshot().output_dir.display()
    );
    let events = engine.subscribe();
    engine.start();
    let mut report = None;
    loop {
        while let Ok(event) = events.try_recv() {
            match event {
                BatchEvent::ItemUpdated { index, item } => {
                    print_item(index, total, &item.state, item.title.as_deref())
                }
                BatchEvent::Finished { report: r } => report = Some(r),
                BatchEvent::Started | BatchEvent::Paused | BatchEvent::Resumed => {}
            }
        }
        if report.is_some() || !engine.is_running() {
            break;
        }
        if ctx.stopping() {
            eprintln!("Stopping the queue; resume later with --resume.");
            engine.stop();
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    engine.wait();
    for event in events.try_iter() {
        if let BatchEvent::Finished { report: r } = event {
            report = Some(r);
        }
    }
    let report = report.unwrap_or_else(|| {
        vertistage_core::batch::BatchReport::from_queue(&engine.snapshot(), 0.0)
    });
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("{} ({})", report.headline(), hms(report.elapsed_sec));
        for item in report.items.iter().filter(|i| i.error.is_some()) {
            println!(
                "  #{} {}: {}",
                item.index,
                item.source,
                item.error.as_deref().unwrap_or_default()
            );
        }
    }
    if report.failed > 0 {
        bail!("{} item(s) failed", report.failed);
    }
    Ok(())
}

fn print_item(index: usize, total: usize, state: &ItemState, title: Option<&str>) {
    let label = title.unwrap_or("…");
    let detail = match state {
        ItemState::Downloading { progress_pct } => format!("downloading {progress_pct:5.1}%"),
        ItemState::Processing {
            progress_pct,
            fps,
            eta_sec,
        } => {
            format!(
                "processing {progress_pct:5.1}% {fps:5.1} fps{}",
                eta_sec.map_or_else(String::new, |s| format!(" ETA {}", hms(f64::from(s))))
            )
        }
        ItemState::Completed { output_path, .. } => format!("done → {}", output_path.display()),
        ItemState::Failed { reason, attempts } => {
            format!("FAILED after {attempts} attempt(s): {reason}")
        }
        other => other.label().to_owned(),
    };
    eprintln!("[{}/{total}] {label}: {detail}", index + 1);
}
