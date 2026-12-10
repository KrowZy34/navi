pub mod error;
pub mod traits;
pub mod whisper;

pub use error::SttError;
pub use traits::{SttEngine, SttResult};
pub use whisper::{MockSttEngine, WhisperCliSttEngine, WhisperHttpSttEngine};
