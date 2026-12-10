use crate::stt::error::SttError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SttResult {
    Text(String),
    NoSpeech,
}

pub trait SttEngine: Send + Sync {
    fn transcribe(
        &self,
        audio: &[f32],
    ) -> impl std::future::Future<Output = Result<SttResult, SttError>> + Send;
}
