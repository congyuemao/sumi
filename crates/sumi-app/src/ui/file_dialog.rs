//! The system's file dialogs, owned by the main window.

/// A system file dialog that keeps the main window waiting behind it. A
/// dialog without an owner can end up under the window, which then looks
/// frozen, and clicks on the canvas are kept and paint once it closes.
pub fn new() -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    #[cfg(windows)]
    if let Some(owner) = owner::MainWindow::get() {
        return dialog.set_parent(&owner);
    }
    dialog
}

#[cfg(windows)]
mod owner {
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, Win32WindowHandle,
        WindowHandle,
    };
    use std::num::NonZeroIsize;

    pub struct MainWindow(NonZeroIsize);

    impl MainWindow {
        /// `None` before the window has drawn its first frame.
        pub fn get() -> Option<Self> {
            NonZeroIsize::new(crate::ui::pen::main_window() as isize).map(Self)
        }
    }

    impl HasWindowHandle for MainWindow {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: file dialogs run on the main window's own thread,
            // inside its event loop, so the window outlives them.
            Ok(unsafe { WindowHandle::borrow_raw(Win32WindowHandle::new(self.0).into()) })
        }
    }

    impl HasDisplayHandle for MainWindow {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(DisplayHandle::windows())
        }
    }
}
