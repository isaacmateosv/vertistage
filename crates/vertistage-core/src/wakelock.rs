//! OS wake lock held during live output and batch runs, so a sleeping display or idle timer
//! never stalls an overnight queue. Released automatically when dropped.

/// An acquired (or unavailable) wake lock.
pub struct WakeLock {
    inner: Option<keepawake::KeepAwake>,
}

impl std::fmt::Debug for WakeLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WakeLock")
            .field("active", &self.is_active())
            .finish()
    }
}

impl WakeLock {
    /// Prevents idle and system sleep (the display may still turn off). Failure — e.g. no D-Bus
    /// session in a container — is logged and the work continues without a lock.
    pub fn acquire(reason: &str) -> Self {
        let result = keepawake::Builder::default()
            .display(false)
            .idle(true)
            .sleep(true)
            .reason(reason)
            .app_name("VertiStage")
            .app_reverse_domain("com.vertistage.studio")
            .create();
        match result {
            Ok(lock) => {
                tracing::debug!(reason, "wake lock acquired");
                Self { inner: Some(lock) }
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not acquire a wake lock; the computer may sleep");
                Self { inner: None }
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.inner.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquiring_never_panics() {
        let lock = WakeLock::acquire("test");
        let _ = lock.is_active();
        drop(lock);
    }
}
