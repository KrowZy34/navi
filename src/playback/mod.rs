pub mod sink;

use crate::synthesis::traits::AudioBuffer;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

pub use sink::CpalAudioSink;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum PlaybackError {
    #[error("Audio output device unavailable: {0}")]
    DeviceUnavailable(String),

    #[error("Playback stream error: {0}")]
    StreamError(String),

    #[error("Playback failed: {0}")]
    PlaybackFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Completed,
    Cancelled,
}

pub trait AudioSink: Send + Sync {
    fn play(
        &self,
        audio: AudioBuffer,
        cancel: CancellationToken,
    ) -> impl std::future::Future<Output = Result<PlaybackStatus, PlaybackError>> + Send;
}

pub struct MockAudioSink {
    played_buffers: Mutex<Vec<AudioBuffer>>,
    cancelled_count: AtomicUsize,
    completed_count: AtomicUsize,
    fail_next: Mutex<Option<PlaybackError>>,
    pub playback_delay_per_chunk: Duration,
}

impl Default for MockAudioSink {
    fn default() -> Self {
        Self::new()
    }
}

impl MockAudioSink {
    pub fn new() -> Self {
        Self {
            played_buffers: Mutex::new(Vec::new()),
            cancelled_count: AtomicUsize::new(0),
            completed_count: AtomicUsize::new(0),
            fail_next: Mutex::new(None),
            playback_delay_per_chunk: Duration::from_millis(5),
        }
    }

    pub fn set_fail_next(&self, error: PlaybackError) {
        *self.fail_next.lock().unwrap() = Some(error);
    }

    pub fn played_buffers(&self) -> Vec<AudioBuffer> {
        self.played_buffers.lock().unwrap().clone()
    }

    pub fn cancelled_count(&self) -> usize {
        self.cancelled_count.load(Ordering::SeqCst)
    }

    pub fn completed_count(&self) -> usize {
        self.completed_count.load(Ordering::SeqCst)
    }
}

impl AudioSink for MockAudioSink {
    async fn play(
        &self,
        audio: AudioBuffer,
        cancel: CancellationToken,
    ) -> Result<PlaybackStatus, PlaybackError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }

        if audio.is_empty() {
            self.completed_count.fetch_add(1, Ordering::SeqCst);
            return Ok(PlaybackStatus::Completed);
        }

        self.played_buffers.lock().unwrap().push(audio.clone());

        // Simulate streaming in 10-chunk intervals, checking cancellation token
        let num_chunks = 10;
        for _ in 0..num_chunks {
            tokio::select! {
                _ = cancel.cancelled() => {
                    self.cancelled_count.fetch_add(1, Ordering::SeqCst);
                    return Ok(PlaybackStatus::Cancelled);
                }
                _ = tokio::time::sleep(self.playback_delay_per_chunk) => {}
            }
        }

        self.completed_count.fetch_add(1, Ordering::SeqCst);
        Ok(PlaybackStatus::Completed)
    }
}
