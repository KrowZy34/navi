use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

/// Lock-free single-producer single-consumer circular ring buffer for real-time audio.
pub struct AudioRingBuffer {
    pub tx: HeapProd<f32>,
    pub rx: HeapCons<f32>,
}

impl AudioRingBuffer {
    /// Initializes a heap-allocated ring buffer with the specified capacity.
    pub fn new(capacity: usize) -> Self {
        let rb = HeapRb::<f32>::new(capacity);
        let (tx, rx) = rb.split();
        Self { tx, rx }
    }

    /// Pushes samples into the ring buffer. If buffer capacity is exceeded,
    /// excess samples are discarded wait-free and the dropped sample count is returned.
    pub fn push_with_overrun(tx: &mut HeapProd<f32>, samples: &[f32]) -> usize {
        let pushed = tx.push_slice(samples);
        samples.len().saturating_sub(pushed)
    }

    /// Pops up to `dest.len()` samples into `dest`, returning the number of samples read.
    pub fn read_samples(rx: &mut HeapCons<f32>, dest: &mut [f32]) -> usize {
        rx.pop_slice(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ring_buffer_spsc_transfer() {
        let mut buffer = AudioRingBuffer::new(16);
        let input = [1.0f32, 2.0, 3.0, 4.0];

        let dropped = AudioRingBuffer::push_with_overrun(&mut buffer.tx, &input);
        assert_eq!(dropped, 0);

        let mut output = [0.0f32; 4];
        let read = AudioRingBuffer::read_samples(&mut buffer.rx, &mut output);
        assert_eq!(read, 4);
        assert_eq!(output, input);
    }

    #[test]
    fn test_ring_buffer_overrun_drop_handling() {
        // Buffer capacity of 4
        let mut buffer = AudioRingBuffer::new(4);
        let input = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];

        // Pushing 6 samples to capacity 4
        let dropped = AudioRingBuffer::push_with_overrun(&mut buffer.tx, &input);
        assert_eq!(dropped, 2);

        // Verify first 4 samples were retained
        let mut output = [0.0f32; 4];
        let read = AudioRingBuffer::read_samples(&mut buffer.rx, &mut output);
        assert_eq!(read, 4);
        assert_eq!(output, [1.0, 2.0, 3.0, 4.0]);

        // Further reads return 0
        let mut empty = [0.0f32; 2];
        let read_empty = AudioRingBuffer::read_samples(&mut buffer.rx, &mut empty);
        assert_eq!(read_empty, 0);
    }
}
