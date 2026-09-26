use ringbuf::traits::{Consumer, Observer};
use teto_assistant::audio::buffer::AudioRingBuffer;
use teto_assistant::audio::error::AudioCaptureError;
use teto_assistant::audio::resampler::Resampler;
use teto_assistant::audio::source::{AudioSource, MockAudioSource};

#[test]
fn test_48k_stereo_downmix_and_resample() {
    // 480 stereo frames = 960 interleaved samples
    let mut stereo_data = Vec::with_capacity(960);
    for i in 0..480 {
        let t = i as f32 / 48000.0;
        let left = (2.0 * std::f32::consts::PI * 440.0 * t).sin();
        let right = (2.0 * std::f32::consts::PI * 880.0 * t).sin();
        stereo_data.push(left);
        stereo_data.push(right);
    }

    let mut resampler = Resampler::new(48000, 2, 480).expect("Resampler initialization failed");
    let resampled = resampler.resample(&stereo_data).expect("Resampling failed");

    // Downmixed and resampled from 48000 to 16000 (3:1 ratio) -> 160 samples
    assert_eq!(resampled.len(), 160);
}

#[test]
fn test_44k1_mono_resample() {
    // 441 mono samples (10 ms at 44.1kHz)
    let mut mono_data = Vec::with_capacity(441);
    for i in 0..441 {
        let t = i as f32 / 44100.0;
        mono_data.push((2.0 * std::f32::consts::PI * 440.0 * t).sin());
    }

    let mut resampler = Resampler::new(44100, 1, 441).expect("Resampler initialization failed");
    let resampled = resampler.resample(&mono_data).expect("Resampling failed");

    // 441 frames @ 44.1kHz -> 160 frames @ 16kHz
    assert_eq!(resampled.len(), 160);
}

#[test]
fn test_mock_audio_source_streaming() {
    // 2 chunks of 480 stereo frames
    let chunk1 = vec![0.5f32; 960];
    let chunk2 = vec![-0.5f32; 960];
    let chunks = vec![chunk1, chunk2];

    let mut mock = MockAudioSource::new(48000, 2, chunks);
    let mut ring_buffer = AudioRingBuffer::new(1024);

    mock.start(ring_buffer.tx)
        .expect("Mock source start failed");

    let mut received = Vec::new();
    let mut batch = [0.0f32; 160];
    loop {
        let read = ring_buffer.rx.pop_slice(&mut batch);
        if read == 0 {
            break;
        }
        received.extend_from_slice(&batch[..read]);
    }

    // 2 chunks * 160 samples each = 320 samples
    assert_eq!(received.len(), 320);
    assert_eq!(mock.dropped_frames, 0);
}

#[test]
fn test_ring_buffer_overrun_protection() {
    // Capacity of 160 samples
    let mut ring_buffer = AudioRingBuffer::new(160);
    let excess_data = vec![1.0f32; 320];

    // Pushing 320 samples into capacity 160
    let dropped = AudioRingBuffer::push_with_overrun(&mut ring_buffer.tx, &excess_data);

    assert_eq!(dropped, 160);
    assert_eq!(ring_buffer.rx.occupied_len(), 160);
}

#[test]
fn test_unsupported_format_error() {
    let res = Resampler::new(0, 2, 480);
    match res {
        Err(AudioCaptureError::UnsupportedFormat(_)) => (),
        other => panic!("Expected UnsupportedFormat error, got {:?}", other),
    }

    let mut mock = MockAudioSource::new(0, 1, vec![vec![1.0; 100]]);
    let ring_buffer = AudioRingBuffer::new(100);
    let start_res = mock.start(ring_buffer.tx);
    assert!(matches!(
        start_res,
        Err(AudioCaptureError::UnsupportedFormat(_))
    ));
}
