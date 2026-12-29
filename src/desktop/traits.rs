use crate::desktop::error::DesktopError;
use crate::desktop::models::{KittyOsWindow, NiriWindow, NiriWorkspace};

pub trait NiriClient: Send + Sync {
    fn list_windows(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<NiriWindow>, DesktopError>> + Send;
    fn list_workspaces(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<NiriWorkspace>, DesktopError>> + Send;
    fn focus_window(
        &self,
        id: u64,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
    fn switch_workspace(
        &self,
        workspace: u64,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
    fn focus_workspace_by_name(
        &self,
        name: &str,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
    fn set_workspace_name(
        &self,
        name: &str,
        workspace: Option<u64>,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
    fn screenshot_window(
        &self,
        id: Option<u64>,
        path: &std::path::Path,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;
}

pub trait KittyClient: Send + Sync {
    fn resolve_socket_for_pid(&self, pid: i32) -> Option<String>;

    fn list_windows(
        &self,
        socket_path: &str,
    ) -> impl std::future::Future<Output = Result<Vec<KittyOsWindow>, DesktopError>> + Send;

    fn get_text(
        &self,
        socket_path: &str,
        kitty_window_id: u64,
        extent: &str,
    ) -> impl std::future::Future<Output = Result<String, DesktopError>> + Send;

    fn send_text_to_socket(
        &self,
        socket_path: &str,
        kitty_window_id: u64,
        text: &str,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;

    fn send_text(
        &self,
        window_id: u64,
        text: &str,
    ) -> impl std::future::Future<Output = Result<(), DesktopError>> + Send;

    fn spawn_kitty(&self) -> impl std::future::Future<Output = Result<u64, DesktopError>> + Send;
}
