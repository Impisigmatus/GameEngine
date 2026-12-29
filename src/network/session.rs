use std::{
    future::Future,
    io,
    thread::{self, JoinHandle},
};

use tokio::sync::oneshot::{self, error::TryRecvError};

/// Owns cancellation for a network task running on a separate thread.
///
/// The supplied task decides how to handle cancellation so it can perform
/// protocol-specific shutdown. Dropping the worker requests cancellation.
pub struct SessionWorker {
    stop: Option<oneshot::Sender<()>>,
    result: Option<oneshot::Receiver<io::Result<()>>>,
}

impl SessionWorker {
    pub fn spawn<F, Fut>(name: &str, run: F) -> io::Result<(Self, JoinHandle<()>)>
    where
        F: FnOnce(oneshot::Receiver<()>) -> Fut + Send + 'static,
        Fut: Future<Output = io::Result<()>>,
    {
        let (stop, stopped) = oneshot::channel();
        let (finished, result) = oneshot::channel();
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            let outcome = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .and_then(|runtime| runtime.block_on(async { run(stopped).await }));
            let _ = finished.send(outcome);
        })?;
        Ok((
            Self {
                stop: Some(stop),
                result: Some(result),
            },
            thread,
        ))
    }

    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }

    /// Check completion without blocking. A completed outcome is consumed.
    /// Returns `Closed` if it was already read or the worker exited without an outcome.
    pub fn try_result(&mut self) -> Result<io::Result<()>, TryRecvError> {
        let result = self.result.as_mut().ok_or(TryRecvError::Closed)?.try_recv();
        if !matches!(result, Err(TryRecvError::Empty)) {
            self.result = None;
        }
        result
    }

    /// Await and consume completion. Dropping the waiting future leaves it available.
    /// Returns `Closed` if it was already read or the worker exited without an outcome.
    pub async fn result(&mut self) -> Result<io::Result<()>, TryRecvError> {
        let result = self.result.as_mut().ok_or(TryRecvError::Closed)?.await;
        self.result = None;
        result.map_err(|_| TryRecvError::Closed)
    }
}

impl Drop for SessionWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Parameters sufficient to start another session using the same game profile.
/// The game owns the profile, including any opaque credentials it needs.
#[derive(Clone)]
pub struct Reconnect<T>(T);

impl<T> Reconnect<T> {
    pub fn new(profile: T) -> Self {
        Self(profile)
    }

    pub fn connect<R>(&self, start: impl FnOnce(&T) -> io::Result<R>) -> io::Result<R> {
        start(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_is_consumed_once_and_canceling_the_wait_does_not_consume_it() {
        let (mut worker, thread) = SessionWorker::spawn("outcome-test", |stop| async {
            stop.await.map_err(io::Error::other)?;
            Ok(())
        })
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let timed_out = tokio::time::timeout(std::time::Duration::ZERO, worker.result()).await;
            assert!(timed_out.is_err());
            worker.stop();
            worker.result().await.unwrap().unwrap();
            assert!(matches!(worker.result().await, Err(TryRecvError::Closed)));
            assert!(matches!(worker.try_result(), Err(TryRecvError::Closed)));
        });
        thread.join().unwrap();

        let (mut worker, thread) = SessionWorker::spawn("poll-test", |_| async { Ok(()) }).unwrap();
        thread.join().unwrap();
        worker.try_result().unwrap().unwrap();
        assert!(matches!(
            runtime.block_on(worker.result()),
            Err(TryRecvError::Closed)
        ));
    }

    #[test]
    fn cancellation_and_restart_have_independent_outcomes() {
        let profile = Reconnect::new("session-test");
        let (mut worker, thread) = profile
            .connect(|name| {
                SessionWorker::spawn(name, |stop| async {
                    stop.await.map_err(io::Error::other)?;
                    Ok(())
                })
            })
            .unwrap();
        assert!(matches!(
            worker.try_result(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        worker.stop();
        thread.join().unwrap();
        worker.try_result().unwrap().unwrap();

        let (mut worker, thread) = profile
            .connect(|name| {
                SessionWorker::spawn(name, |_| async {
                    Err(io::Error::new(
                        io::ErrorKind::ConnectionRefused,
                        "game handshake failed",
                    ))
                })
            })
            .unwrap();
        thread.join().unwrap();
        assert_eq!(
            worker.try_result().unwrap().unwrap_err().kind(),
            io::ErrorKind::ConnectionRefused
        );
    }
}
