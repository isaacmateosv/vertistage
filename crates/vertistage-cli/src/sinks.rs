//! Live output flags shared by `run`: platform texture sharing, shared memory, network streams
//! and the one-click OBS setup.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, Result};
use clap::Args;
use vertistage_core::live::FrameSink;
use vertistage_core::media::ffmpeg::FfmpegTools;
use vertistage_core::profile::Profile;
use vertistage_outputs::obs::{ObsClient, ObsConfig};
use vertistage_outputs::{
    DEFAULT_SOURCE_NAME, DEFAULT_SRT_PORT, SinkConfig, SinkContext, build_sink,
};

#[derive(Debug, Default, Args)]
pub struct SinkArgs {
    /// Publish a Syphon server (macOS) with this name.
    #[arg(long, num_args = 0..=1, default_missing_value = DEFAULT_SOURCE_NAME)]
    pub syphon: Option<String>,
    /// Publish a Spout2 sender (Windows) with this name.
    #[arg(long, num_args = 0..=1, default_missing_value = DEFAULT_SOURCE_NAME)]
    pub spout: Option<String>,
    /// Write to a v4l2loopback device (Linux), e.g. /dev/video10.
    #[arg(long)]
    pub v4l2: Option<PathBuf>,
    /// Publish the shared-memory ring for the VertiStage OBS plugin / virtual camera.
    #[arg(long)]
    pub shm: bool,
    /// Serve a local SRT stream on this port (OBS Media Source connects as caller).
    #[arg(long, num_args = 0..=1, default_missing_value = "9710")]
    pub srt_out: Option<u16>,
    /// Address the SRT listener binds to (127.0.0.1 = this computer only).
    #[arg(long, default_value = "127.0.0.1")]
    pub srt_bind: String,
    /// Stream MPEG-TS over UDP to HOST:PORT.
    #[arg(long)]
    pub udp_out: Option<String>,
    /// Push to an RTMP URL.
    #[arg(long)]
    pub rtmp_out: Option<String>,
    /// Connect to OBS and add the VertiStage source to the current scene.
    #[arg(long)]
    pub obs: bool,
    #[arg(long, default_value = "127.0.0.1")]
    pub obs_host: String,
    #[arg(long, default_value_t = vertistage_outputs::obs::DEFAULT_PORT)]
    pub obs_port: u16,
}

impl SinkArgs {
    pub fn any(&self) -> bool {
        self.syphon.is_some()
            || self.spout.is_some()
            || self.v4l2.is_some()
            || self.shm
            || self.srt_out.is_some()
            || self.udp_out.is_some()
            || self.rtmp_out.is_some()
    }

    fn configs(&self) -> Result<Vec<SinkConfig>> {
        let mut configs = Vec::new();
        if let Some(name) = &self.syphon {
            configs.push(SinkConfig::Syphon { name: name.clone() });
        }
        if let Some(name) = &self.spout {
            configs.push(SinkConfig::Spout2 { name: name.clone() });
        }
        if let Some(device) = &self.v4l2 {
            configs.push(SinkConfig::V4l2Loopback {
                device: device.clone(),
            });
        }
        if self.shm {
            configs.push(SinkConfig::SharedMemory {
                name: String::from(vertistage_outputs::shm::DEFAULT_NAME),
            });
        }
        if let Some(port) = self.srt_out {
            configs.push(SinkConfig::Srt {
                bind: self.srt_bind.clone(),
                port: if port == 0 { DEFAULT_SRT_PORT } else { port },
                latency_ms: 20,
            });
        }
        if let Some(target) = &self.udp_out {
            let (host, port) = target
                .rsplit_once(':')
                .context("--udp-out expects HOST:PORT")?;
            configs.push(SinkConfig::Udp {
                host: host.to_owned(),
                port: port.parse().context("invalid UDP port")?,
            });
        }
        if let Some(url) = &self.rtmp_out {
            configs.push(SinkConfig::Rtmp { url: url.clone() });
        }
        Ok(configs)
    }
}

/// Builds the requested sinks and, with `--obs`, adds the matching source to OBS.
pub fn build_sinks(
    args: &SinkArgs,
    tools: &FfmpegTools,
    profile: &Profile,
) -> Result<Vec<Box<dyn FrameSink>>> {
    let configs = args.configs()?;
    let ctx = SinkContext {
        tools: Some(tools.clone()),
        fps: 60.0,
        encoder: tools.choose_encoder(profile.output.encoder),
        bitrate_kbps: profile.output.bitrate_kbps,
    };
    let mut sinks = Vec::with_capacity(configs.len());
    for config in &configs {
        sinks.push(
            build_sink(config, &ctx)
                .with_context(|| format!("cannot start the {} output", config.kind()))?,
        );
    }
    if args.obs {
        let source = configs.iter().find_map(SinkConfig::obs_source).context(
            "--obs needs an output OBS can read: --syphon, --spout, --v4l2, --srt-out or --udp-out",
        )?;
        // The password comes from the environment so it never lands in shell history.
        let config = ObsConfig {
            host: args.obs_host.clone(),
            port: args.obs_port,
            password: std::env::var("VERTISTAGE_OBS_PASSWORD").ok(),
        };
        let mut client = ObsClient::connect(&config, Duration::from_secs(5))?;
        let setup = client.add_source(&source)?;
        eprintln!(
            "OBS: {} \"{}\" in scene \"{}\"",
            if setup.created { "added" } else { "updated" },
            setup.input,
            setup.scene
        );
    }
    Ok(sinks)
}
