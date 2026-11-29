//! OBS Studio integration through obs-websocket v5 (built into OBS 28+): connect, authenticate,
//! and add the VertiStage source to the current scene with one click.

use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tungstenite::{Message, WebSocket};

/// Default obs-websocket port.
pub const DEFAULT_PORT: u16 = 4455;
/// Name of the input VertiStage creates in OBS.
pub const SOURCE_NAME: &str = "VertiStage Live";

#[derive(Debug, Error)]
pub enum ObsError {
    #[error(
        "cannot reach OBS at {0}: is OBS running with the WebSocket server enabled (Tools → WebSocket Server Settings)?"
    )]
    Unreachable(String),
    #[error("OBS requires a password; enter the one from Tools → WebSocket Server Settings")]
    PasswordRequired,
    #[error("OBS rejected the connection: {0}")]
    Rejected(String),
    #[error("OBS request {request} failed ({code}): {comment}")]
    Request {
        request: String,
        code: i64,
        comment: String,
    },
    #[error("unexpected message from OBS: {0}")]
    Protocol(String),
    #[error("OBS connection error: {0}")]
    Socket(String),
}

impl From<tungstenite::Error> for ObsError {
    fn from(err: tungstenite::Error) -> Self {
        Self::Socket(err.to_string())
    }
}

/// Connection settings (the password lives only in memory or the app's private store, never
/// in profiles or logs).
#[derive(Clone, PartialEq, Eq)]
pub struct ObsConfig {
    pub host: String,
    pub port: u16,
    pub password: Option<String>,
}

impl std::fmt::Debug for ObsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObsConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("password", &self.password.as_ref().map(|_| "<set>"))
            .finish()
    }
}

impl Default for ObsConfig {
    fn default() -> Self {
        Self {
            host: String::from("127.0.0.1"),
            port: DEFAULT_PORT,
            password: None,
        }
    }
}

/// How OBS should receive the VertiStage output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObsSource {
    /// macOS Syphon client (`syphon-input`).
    Syphon { server: String, app_name: String },
    /// Windows Spout2 plugin (`spout_capture`).
    Spout { sender: String },
    /// Linux video capture device (`v4l2_input`).
    V4l2 { device: PathBuf },
    /// Media Source reading the local SRT / UDP stream (`ffmpeg_source`).
    MediaSource { url: String },
    /// The VertiStage OBS plugin reading the shared-memory ring (`vertistage_source`).
    Plugin { shm_name: String },
}

impl ObsSource {
    pub fn input_kind(&self) -> &'static str {
        match self {
            Self::Syphon { .. } => "syphon-input",
            Self::Spout { .. } => "spout_capture",
            Self::V4l2 { .. } => "v4l2_input",
            Self::MediaSource { .. } => "ffmpeg_source",
            Self::Plugin { .. } => "vertistage_source",
        }
    }

    pub fn settings(&self) -> Value {
        match self {
            Self::Syphon { server, app_name } => {
                json!({ "name": server, "app_name": app_name, "uuid": "" })
            }
            Self::Spout { sender } => json!({ "spoutsenders": sender }),
            Self::V4l2 { device } => json!({ "device_id": device.display().to_string() }),
            Self::MediaSource { url } => json!({
                "is_local_file": false,
                "input": url,
                "input_format": "mpegts",
                "hw_decode": true,
                "buffering_mb": 0,
                "reconnect_delay_sec": 1,
                "restart_on_activate": true,
                "clear_on_media_end": false,
                "close_when_inactive": false,
            }),
            Self::Plugin { shm_name } => json!({ "shm_name": shm_name }),
        }
    }
}

/// Outcome of [`ObsClient::add_source`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSetup {
    pub scene: String,
    pub input: String,
    /// False when the input already existed and was only added to the scene.
    pub created: bool,
}

/// OBS streaming / recording state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputState {
    pub streaming: bool,
    pub recording: bool,
}

/// `base64(sha256(base64(sha256(password + salt)) + challenge))`.
pub fn auth_response(password: &str, salt: &str, challenge: &str) -> String {
    let secret = BASE64.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    BASE64.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

/// A connected, identified obs-websocket session.
pub struct ObsClient {
    socket: WebSocket<TcpStream>,
    next_id: u64,
    obs_version: String,
}

impl std::fmt::Debug for ObsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObsClient")
            .field("obs_version", &self.obs_version)
            .finish_non_exhaustive()
    }
}

impl ObsClient {
    /// Connects and completes the Hello / Identify handshake.
    pub fn connect(config: &ObsConfig, timeout: Duration) -> Result<Self, ObsError> {
        let endpoint = format!("{}:{}", config.host, config.port);
        let address: SocketAddr = endpoint
            .to_socket_addrs()
            .map_err(|_| ObsError::Unreachable(endpoint.clone()))?
            .next()
            .ok_or_else(|| ObsError::Unreachable(endpoint.clone()))?;
        let stream = TcpStream::connect_timeout(&address, timeout)
            .map_err(|_| ObsError::Unreachable(endpoint.clone()))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| ObsError::Socket(e.to_string()))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| ObsError::Socket(e.to_string()))?;
        let url = format!("ws://{endpoint}");
        let (socket, _) = tungstenite::client::client(url.as_str(), stream)
            .map_err(|e| ObsError::Socket(e.to_string()))?;
        let mut client = Self {
            socket,
            next_id: 1,
            obs_version: String::new(),
        };

        let hello = client.receive_op(0)?;
        client.obs_version = hello["obsWebSocketVersion"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned();
        let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": 0 });
        if let Some(auth) = hello.get("authentication") {
            let password = config
                .password
                .as_deref()
                .filter(|p| !p.is_empty())
                .ok_or(ObsError::PasswordRequired)?;
            let (Some(salt), Some(challenge)) = (auth["salt"].as_str(), auth["challenge"].as_str())
            else {
                return Err(ObsError::Protocol(String::from(
                    "authentication without salt/challenge",
                )));
            };
            identify["authentication"] = json!(auth_response(password, salt, challenge));
        }
        client.send(&json!({ "op": 1, "d": identify }))?;
        client.receive_op(2).map_err(|err| match err {
            ObsError::Socket(message) => ObsError::Rejected(message),
            other => other,
        })?;
        Ok(client)
    }

    /// obs-websocket version reported in Hello.
    pub fn obs_websocket_version(&self) -> &str {
        &self.obs_version
    }

    fn send(&mut self, value: &Value) -> Result<(), ObsError> {
        self.socket.send(Message::text(value.to_string()))?;
        Ok(())
    }

    /// Waits for a message with opcode `op`, skipping events.
    fn receive_op(&mut self, op: u64) -> Result<Value, ObsError> {
        loop {
            match self.socket.read()? {
                Message::Text(text) => {
                    let message: Value = serde_json::from_str(text.as_str())
                        .map_err(|e| ObsError::Protocol(e.to_string()))?;
                    match message["op"].as_u64() {
                        Some(found) if found == op => return Ok(message["d"].clone()),
                        Some(5) => continue,
                        other => {
                            return Err(ObsError::Protocol(format!(
                                "expected op {op}, got {other:?}"
                            )));
                        }
                    }
                }
                Message::Close(frame) => {
                    let reason = frame.map_or_else(
                        || String::from("connection closed"),
                        |f| format!("{} ({})", f.reason, u16::from(f.code)),
                    );
                    return Err(
                        if reason.contains("4009")
                            || reason.to_ascii_lowercase().contains("authentication")
                        {
                            ObsError::Rejected(String::from("wrong password"))
                        } else {
                            ObsError::Rejected(reason)
                        },
                    );
                }
                _ => continue,
            }
        }
    }

    /// Sends a request and returns its `responseData`.
    pub fn request(&mut self, request_type: &str, data: Value) -> Result<Value, ObsError> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        self.send(&json!({ "op": 6, "d": { "requestType": request_type, "requestId": id, "requestData": data } }))?;
        loop {
            let response = self.receive_op(7)?;
            if response["requestId"] != id.as_str() {
                continue;
            }
            let status = &response["requestStatus"];
            if status["result"].as_bool() == Some(true) {
                return Ok(response["responseData"].clone());
            }
            return Err(ObsError::Request {
                request: request_type.to_owned(),
                code: status["code"].as_i64().unwrap_or(-1),
                comment: status["comment"]
                    .as_str()
                    .unwrap_or("no details")
                    .to_owned(),
            });
        }
    }

    pub fn current_scene(&mut self) -> Result<String, ObsError> {
        let data = self.request("GetCurrentProgramScene", json!({}))?;
        data["currentProgramSceneName"]
            .as_str()
            .or_else(|| data["sceneName"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| ObsError::Protocol(String::from("no current scene")))
    }

    /// Input kinds OBS can create (to check that the Syphon / Spout plugin is installed).
    pub fn input_kinds(&mut self) -> Result<Vec<String>, ObsError> {
        let data = self.request("GetInputKindList", json!({ "unversioned": true }))?;
        Ok(data["inputKinds"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|k| k.as_str().map(str::to_owned))
            .collect())
    }

    pub fn output_state(&mut self) -> Result<OutputState, ObsError> {
        let stream = self.request("GetStreamStatus", json!({}))?;
        let record = self.request("GetRecordStatus", json!({}))?;
        Ok(OutputState {
            streaming: stream["outputActive"].as_bool().unwrap_or(false),
            recording: record["outputActive"].as_bool().unwrap_or(false),
        })
    }

    /// Adds the VertiStage input to the current program scene (creating it if needed) and
    /// fits it to the canvas.
    pub fn add_source(&mut self, source: &ObsSource) -> Result<SourceSetup, ObsError> {
        if !self.input_kinds()?.iter().any(|k| k == source.input_kind()) {
            return Err(ObsError::Request {
                request: String::from("CreateInput"),
                code: 0,
                comment: format!(
                    "OBS has no `{}` source; install the matching OBS plugin or use the SRT output",
                    source.input_kind()
                ),
            });
        }
        let scene = self.current_scene()?;
        let inputs = self.request("GetInputList", json!({}))?;
        let exists = inputs["inputs"]
            .as_array()
            .is_some_and(|list| list.iter().any(|i| i["inputName"] == SOURCE_NAME));
        let item_id = if exists {
            self.request("SetInputSettings", json!({ "inputName": SOURCE_NAME, "inputSettings": source.settings(), "overlay": true }))?;
            let items = self.request("GetSceneItemList", json!({ "sceneName": scene }))?;
            let existing = items["sceneItems"]
                .as_array()
                .and_then(|list| list.iter().find(|i| i["sourceName"] == SOURCE_NAME))
                .and_then(|i| i["sceneItemId"].as_i64());
            match existing {
                Some(id) => id,
                None => self.request(
                    "CreateSceneItem",
                    json!({ "sceneName": scene, "sourceName": SOURCE_NAME }),
                )?["sceneItemId"]
                    .as_i64()
                    .unwrap_or(-1),
            }
        } else {
            let data = self.request(
                "CreateInput",
                json!({ "sceneName": scene, "inputName": SOURCE_NAME, "inputKind": source.input_kind(), "inputSettings": source.settings(), "sceneItemEnabled": true }),
            )?;
            data["sceneItemId"].as_i64().unwrap_or(-1)
        };
        if item_id >= 0 {
            let video = self.request("GetVideoSettings", json!({}))?;
            let (width, height) = (
                video["baseWidth"].as_f64().unwrap_or(1080.0),
                video["baseHeight"].as_f64().unwrap_or(1920.0),
            );
            let transform = json!({ "positionX": 0.0, "positionY": 0.0, "boundsType": "OBS_BOUNDS_SCALE_INNER", "boundsWidth": width, "boundsHeight": height, "boundsAlignment": 0 });
            if let Err(err) = self.request("SetSceneItemTransform", json!({ "sceneName": scene, "sceneItemId": item_id, "sceneItemTransform": transform })) {
                tracing::warn!(error = %err, "could not fit the VertiStage source to the OBS canvas");
            }
        }
        Ok(SourceSetup {
            scene,
            input: String::from(SOURCE_NAME),
            created: !exists,
        })
    }

    /// Removes the VertiStage input from OBS (every scene), e.g. when VertiStage is uninstalled.
    /// Returns `false` when there was nothing to remove.
    pub fn remove_source(&mut self) -> Result<bool, ObsError> {
        let inputs = self.request("GetInputList", json!({}))?;
        let exists = inputs["inputs"]
            .as_array()
            .is_some_and(|list| list.iter().any(|i| i["inputName"] == SOURCE_NAME));
        if exists {
            self.request("RemoveInput", json!({ "inputName": SOURCE_NAME }))?;
        }
        Ok(exists)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn auth_matches_the_obs_websocket_reference_algorithm() {
        // Reference values computed with the algorithm from the obs-websocket protocol docs.
        let secret = BASE64.encode(Sha256::digest(b"supersecretpasswordsalty"));
        let expected = BASE64.encode(Sha256::digest(format!("{secret}challenge123").as_bytes()));
        assert_eq!(
            auth_response("supersecretpassword", "salty", "challenge123"),
            expected
        );
        assert_ne!(auth_response("wrong", "salty", "challenge123"), expected);
    }

    #[test]
    fn source_settings_per_kind() {
        let srt = ObsSource::MediaSource {
            url: String::from("srt://127.0.0.1:9710?mode=caller"),
        };
        assert_eq!(srt.input_kind(), "ffmpeg_source");
        assert_eq!(srt.settings()["input"], "srt://127.0.0.1:9710?mode=caller");
        assert_eq!(
            ObsSource::Spout {
                sender: String::from(SOURCE_NAME)
            }
            .settings()["spoutsenders"],
            SOURCE_NAME
        );
        let shown = format!(
            "{:?}",
            ObsConfig {
                password: Some(String::from("hunter2")),
                ..ObsConfig::default()
            }
        );
        assert!(!shown.contains("hunter2"));
    }

    /// A tiny obs-websocket server: Hello with auth, Identify check, scripted request replies.
    fn mock_obs(password: &'static str) -> (u16, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.send(Message::text(json!({"op": 0, "d": {"obsWebSocketVersion": "5.6.0", "rpcVersion": 1, "authentication": {"challenge": "c", "salt": "s"}}}).to_string())).unwrap();
            let Ok(first) = ws.read() else {
                return Vec::new();
            };
            let identify: Value =
                serde_json::from_str(first.to_text().unwrap_or("{}")).unwrap_or(Value::Null);
            if identify["d"]["authentication"] != auth_response(password, "s", "c").as_str() {
                let _ = ws.close(Some(tungstenite::protocol::CloseFrame {
                    code: 4009.into(),
                    reason: "Authentication failed.".into(),
                }));
                let _ = ws.flush();
                return Vec::new();
            }
            ws.send(Message::text(
                json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}).to_string(),
            ))
            .unwrap();
            let mut seen = Vec::new();
            while let Ok(message) = ws.read() {
                let Ok(text) = message.to_text() else { break };
                let request: Value = serde_json::from_str(text).unwrap();
                let kind = request["d"]["requestType"].as_str().unwrap().to_owned();
                let data = match kind.as_str() {
                    "GetInputKindList" => json!({"inputKinds": ["ffmpeg_source", "syphon-input"]}),
                    "GetCurrentProgramScene" => json!({"currentProgramSceneName": "Vertical"}),
                    "GetInputList" => json!({"inputs": [{"inputName": "Mic/Aux"}]}),
                    "CreateInput" => json!({"inputUuid": "x", "sceneItemId": 7}),
                    "GetVideoSettings" => json!({"baseWidth": 1080, "baseHeight": 1920}),
                    _ => json!({}),
                };
                seen.push(kind.clone());
                // Interleave an event to prove the client skips them.
                ws.send(Message::text(
                    json!({"op": 5, "d": {"eventType": "CurrentProgramSceneChanged"}}).to_string(),
                ))
                .unwrap();
                ws.send(Message::text(json!({"op": 7, "d": {"requestType": kind, "requestId": request["d"]["requestId"], "requestStatus": {"result": true, "code": 100}, "responseData": data}}).to_string())).unwrap();
            }
            seen
        });
        (port, handle)
    }

    #[test]
    fn adds_the_source_to_the_current_scene() {
        let (port, server) = mock_obs("pw");
        let config = ObsConfig {
            port,
            password: Some(String::from("pw")),
            ..ObsConfig::default()
        };
        let mut client = ObsClient::connect(&config, Duration::from_secs(5)).unwrap();
        assert_eq!(client.obs_websocket_version(), "5.6.0");
        let setup = client
            .add_source(&ObsSource::MediaSource {
                url: String::from("srt://127.0.0.1:9710?mode=caller"),
            })
            .unwrap();
        assert_eq!(
            setup,
            SourceSetup {
                scene: String::from("Vertical"),
                input: String::from(SOURCE_NAME),
                created: true
            }
        );
        drop(client);
        let seen = server.join().unwrap();
        assert_eq!(
            seen,
            [
                "GetInputKindList",
                "GetCurrentProgramScene",
                "GetInputList",
                "CreateInput",
                "GetVideoSettings",
                "SetSceneItemTransform"
            ]
        );
    }

    #[test]
    fn removes_nothing_when_the_source_is_absent() {
        let (port, server) = mock_obs("pw");
        let config = ObsConfig {
            port,
            password: Some(String::from("pw")),
            ..ObsConfig::default()
        };
        let mut client = ObsClient::connect(&config, Duration::from_secs(5)).unwrap();
        assert!(!client.remove_source().unwrap(), "only Mic/Aux exists");
        drop(client);
        assert_eq!(server.join().unwrap(), ["GetInputList"]);
    }

    #[test]
    fn reports_password_problems() {
        let (port, server) = mock_obs("right");
        let missing = ObsClient::connect(
            &ObsConfig {
                port,
                ..ObsConfig::default()
            },
            Duration::from_secs(5),
        );
        assert!(matches!(missing, Err(ObsError::PasswordRequired)));
        drop(server);

        let (port, server) = mock_obs("right");
        let wrong = ObsClient::connect(
            &ObsConfig {
                port,
                password: Some(String::from("wrong")),
                ..ObsConfig::default()
            },
            Duration::from_secs(5),
        );
        assert!(matches!(wrong, Err(ObsError::Rejected(_))), "{wrong:?}");
        let _ = server.join();

        let unreachable = ObsClient::connect(
            &ObsConfig {
                port: 1,
                ..ObsConfig::default()
            },
            Duration::from_millis(500),
        );
        assert!(matches!(unreachable, Err(ObsError::Unreachable(_))));
    }
}
