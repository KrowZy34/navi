use teto_assistant::audio::buffer::AudioRingBuffer;
use teto_assistant::audio::source::{AudioSource, CpalAudioSource};
use teto_assistant::fsm::engine::DaemonFsm;
use tracing::{info, warn};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    info!("Starting Kasane Teto Voice Assistant Daemon (KTV-Daemon)...");

    // Initialize deterministic state machine
    let (fsm, mut state_rx) = DaemonFsm::new(32);
    info!("FSM initialized in state: {:?}", fsm.state());

    // Spawn state change observer
    tokio::spawn(async move {
        while let Ok(state) = state_rx.recv().await {
            info!("State transition broadcast: {:?}", state);
        }
    });

    // Initialize 1-second circular audio buffer (16,000 samples @ 16 kHz)
    let buffer = AudioRingBuffer::new(16_000);
    let mut rx = buffer.rx;

    // Initialize CPAL audio source from default device
    let mut source = CpalAudioSource::new(None);
    match source.start(buffer.tx) {
        Ok(()) => info!("Audio capture pipeline started successfully"),
        Err(err) => warn!(
            "Could not start audio capture device (headless mode active): {}",
            err
        ),
    }

    // Ingestion worker consuming resampled audio from ring buffer
    let ingestion_worker = tokio::spawn(async move {
        let mut sample_batch = [0.0f32; 160];
        loop {
            let read = AudioRingBuffer::read_samples(&mut rx, &mut sample_batch);
            if read > 0 {
                // Downstream ingestion (openWakeWord / Silero VAD)
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Shutdown signal received. Terminating KTV-Daemon...");
        }
    }

    let _ = source.stop();
    ingestion_worker.abort();
    info!("KTV-Daemon shut down cleanly.");
    Ok(())
}
