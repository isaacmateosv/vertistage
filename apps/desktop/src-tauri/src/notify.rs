//! Rate-limited native notifications.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_notification::NotificationExt;

use crate::state::{AppState, lock};

static LAST_SHOWN: LazyLock<Mutex<HashMap<&'static str, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Shows a notification unless notifications are disabled or `key` fired within `min_interval`.
pub fn notify<R: Runtime>(
    app: &AppHandle<R>,
    key: &'static str,
    title: &str,
    body: &str,
    min_interval: Duration,
) {
    let enabled = app
        .try_state::<AppState>()
        .is_none_or(|state| lock(&state.settings).notifications);
    if !enabled {
        return;
    }
    {
        let mut last = lock(&LAST_SHOWN);
        if last.get(key).is_some_and(|t| t.elapsed() < min_interval) {
            return;
        }
        last.insert(key, Instant::now());
    }
    if let Err(err) = app.notification().builder().title(title).body(body).show() {
        tracing::debug!(error = %err, "notification not shown");
    }
}
