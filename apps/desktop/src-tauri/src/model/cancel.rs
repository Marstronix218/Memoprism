//! Stopping a model request that is still running.
//!
//! Cancelling shuts the request's socket down. llama-server drops the task of
//! a client that has gone away, so the model stops working on it instead of
//! finishing an answer nobody will read.

use std::{
    collections::HashMap,
    io,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, LazyLock, Mutex, MutexGuard},
};

#[derive(Debug, Default)]
struct CancelState {
    cancelled: bool,
    stream: Option<UnixStream>,
}

/// Shared by a request and whoever may stop it. Cancelling is permanent.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<Mutex<CancelState>>);

impl CancelToken {
    fn state(&self) -> MutexGuard<'_, CancelState> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn cancel(&self) {
        let mut state = self.state();
        state.cancelled = true;
        if let Some(stream) = state.stream.take() {
            // Already closed by the server: nothing is left to stop.
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.state().cancelled
    }

    /// Ties the token to the connection carrying the request; refuses when it
    /// was cancelled first, so the request is never sent.
    pub(in crate::model) fn attach(&self, stream: &UnixStream) -> io::Result<()> {
        let mut state = self.state();
        if state.cancelled {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        state.stream = Some(stream.try_clone()?);
        Ok(())
    }

    /// Releases the connection once the response is in.
    pub(in crate::model) fn detach(&self) {
        self.state().stream = None;
    }
}

/// Stops kept for requests that had not started (or had just finished).
const MAX_EARLY_CANCELS: usize = 64;

/// Chat requests by the id the app gave them.
#[derive(Debug, Default)]
pub struct RunningRequests(Mutex<HashMap<String, CancelToken>>);

/// Chat requests the app may stop.
pub static CHATS: LazyLock<RunningRequests> = LazyLock::new(RunningRequests::default);

impl RunningRequests {
    fn requests(&self) -> MutexGuard<'_, HashMap<String, CancelToken>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Registers a request until the returned guard is dropped. Without an id
    /// it runs like any other but cannot be stopped.
    pub fn start(&self, id: Option<String>) -> RunningRequest<'_> {
        let token = id
            .as_ref()
            .map(|id| self.requests().entry(id.clone()).or_default().clone())
            .unwrap_or_default();
        RunningRequest {
            requests: self,
            id,
            token,
        }
    }

    /// Stops the request `id`. A stop that overtakes its request is kept, so
    /// the request ends as soon as it starts.
    pub fn cancel(&self, id: &str) {
        let mut requests = self.requests();
        if !requests.contains_key(id) && requests.len() >= MAX_EARLY_CANCELS {
            requests.retain(|_, token| !token.is_cancelled());
        }
        requests.entry(id.to_string()).or_default().cancel();
    }
}

#[derive(Debug)]
pub struct RunningRequest<'a> {
    requests: &'a RunningRequests,
    id: Option<String>,
    pub token: CancelToken,
}

impl Drop for RunningRequest<'_> {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            self.requests.requests().remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_can_be_stopped_before_and_while_it_runs_and_is_forgotten_after() {
        let requests = RunningRequests::default();
        let running = requests.start(Some("a".into()));
        let other = requests.start(Some("b".into()));
        assert!(!running.token.is_cancelled());
        requests.cancel("a");
        assert!(running.token.is_cancelled());
        assert!(!other.token.is_cancelled());
        drop(running);
        assert!(!requests.start(Some("a".into())).token.is_cancelled());

        requests.cancel("early");
        assert!(requests.start(Some("early".into())).token.is_cancelled());
    }

    #[test]
    fn early_stops_never_pile_up_or_drop_a_running_request() {
        let requests = RunningRequests::default();
        let running = requests.start(Some("running".into()));
        for index in 0..500 {
            requests.cancel(&format!("late-{index}"));
        }
        assert!(requests.requests().len() <= MAX_EARLY_CANCELS + 1);
        requests.cancel("running");
        assert!(running.token.is_cancelled());
    }
}
