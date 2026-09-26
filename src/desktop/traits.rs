use crate::desktop::error::DesktopError;
use crate::desktop::models::NiriWindow;

pub trait NiriClient: Send + Sync {
    fn list_windows(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<NiriWindow>, DesktopError>> + Send;
    fn focus_window(
        &self,
        id: u64,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
    fn switch_workspace(
        &self,
        workspace: u64,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
}

pub trait KittyClient: Send + Sync {
    fn send_text(
        &self,
        window_id: u64,
        text: &str,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
    fn spawn_kitty(&self) -> impl std::future::Future<Output = Result<u64, DesktopError>> + Send;
}
