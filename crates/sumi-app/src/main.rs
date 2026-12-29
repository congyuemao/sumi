//! sumi: the painting application.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod canvas;
mod display_bench;
mod environment;
mod gpu_display;
mod i18n;
mod keymap;
mod layers;
mod panels;
mod selecting;
mod selftest;
mod settings_file;
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "every start opens a window of its own there")
)]
mod single_instance;
mod startup_timing;
mod tablet;
mod ui;
mod xform;

fn main() -> eframe::Result {
    startup_timing::start();
    sumi_core::crashlog::install("sumi");
    #[cfg(windows)]
    log_unhandled_exceptions();
    // `SUMI_WINDOW=1400x900` opens an exact, non-maximized window size
    // (used by the self-test so results don't depend on the screen).
    let fixed_size = std::env::var("SUMI_WINDOW").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])
    });
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("sumi")
            // sumi draws its own title bar, as SAI does
            .with_decorations(false)
            .with_inner_size(fixed_size.unwrap_or([1400.0, 900.0]))
            .with_min_inner_size([480.0, 400.0])
            .with_maximized(fixed_size.is_none()),
        wgpu_options: wgpu_options(),
        #[cfg(target_os = "linux")]
        event_loop_builder: through_x11(),
        ..Default::default()
    };
    // Files given on the command line: a double-click in Explorer, "Open
    // with", or files dropped onto sumi.exe. They open like dropped files.
    let files = files_from_args(std::env::args_os().skip(1));
    // sumi is already running: it opens the files instead.
    let instance = match single_instance::claim(&files) {
        single_instance::Claim::Handed => return Ok(()),
        single_instance::Claim::First(instance) => Some(instance),
        single_instance::Claim::Alone => None,
    };
    eframe::run_native(
        "sumi",
        options,
        Box::new(move |cc| {
            let mut app = app::App::new(cc);
            if let Some(instance) = instance {
                instance.listen(cc.egui_ctx.clone());
            }
            if !files.is_empty() {
                app.open_paths(files);
            }
            Ok(Box::new(app))
        }),
    )
}

/// Pen pressure comes from the X server (`tablet/xinput.rs`), so a Wayland
/// session also runs the window through XWayland. Without an X server, or
/// with `SUMI_WAYLAND=1`, it opens on Wayland directly, without pressure.
#[cfg(target_os = "linux")]
fn through_x11() -> Option<eframe::EventLoopBuilderHook> {
    use winit::platform::x11::EventLoopBuilderExtX11 as _;
    let display = std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty());
    (display && std::env::var_os("SUMI_WAYLAND").is_none()).then(|| {
        let hook: eframe::EventLoopBuilderHook = Box::new(|builder| {
            builder.with_x11();
        });
        hook
    })
}

/// The documents named on a command line: every argument that is not an
/// option (`-x`, `--x`, on Windows also `/x`), made absolute against the
/// working folder.
fn files_from_args(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::path::PathBuf> {
    args.filter(|a| {
        let s = a.to_string_lossy();
        // elsewhere every absolute path starts with a slash
        let slash = cfg!(windows) && s.starts_with('/') && !s.starts_with("//");
        !s.is_empty() && !s.starts_with('-') && !slash
    })
    .map(|a| {
        let path = std::path::PathBuf::from(a);
        std::path::absolute(&path).unwrap_or(path)
    })
    .collect()
}

/// Crashes that are not Rust panics (an access violation in a graphics
/// driver, say) also leave a crash log: the exception code and address.
/// Windows Error Reporting still runs afterwards.
#[cfg(windows)]
fn log_unhandled_exceptions() {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };
    stack_overflow::watch();
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows passes valid exception pointers to the filter.
        let (code, address) = unsafe {
            info.as_ref()
                .and_then(|i| i.ExceptionRecord.as_ref())
                .map_or((0, 0), |r| {
                    (r.ExceptionCode as u32, r.ExceptionAddress as usize)
                })
        };
        if code == stack_overflow::CODE {
            stack_overflow::hand_over(address);
            return 0;
        }
        let message = format!("unhandled exception 0x{code:08X} at 0x{address:X}");
        let current = std::thread::current();
        let report = sumi_core::crashlog::Report {
            program: "sumi",
            thread: current.name().unwrap_or("(unnamed)"),
            message: &message,
            location: "",
            backtrace: &std::backtrace::Backtrace::force_capture().to_string(),
        };
        let _ = sumi_core::crashlog::write(
            &sumi_core::crashlog::log_dir(),
            &report,
            std::time::SystemTime::now(),
        );
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    // SAFETY: installs a process-wide filter function with the expected signature.
    unsafe {
        SetUnhandledExceptionFilter(Some(filter));
    }
}

/// A stack overflow leaves the crashed thread a few kilobytes of stack. That
/// is not enough to collect a backtrace and write a file, and a second fault
/// on the way ends the process without a log. So a thread started
/// beforehand writes it, and the crashed one only passes two numbers.
#[cfg(windows)]
mod stack_overflow {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    /// STATUS_STACK_OVERFLOW
    pub const CODE: u32 = 0xC000_00FD;
    static WATCHER: OnceLock<std::thread::Thread> = OnceLock::new();
    /// The address of the overflow; zero until there is one.
    static ADDRESS: AtomicUsize = AtomicUsize::new(0);
    static WRITTEN: AtomicBool = AtomicBool::new(false);

    pub fn watch() {
        let watcher = std::thread::Builder::new()
            .name("crash log".into())
            .spawn(|| {
                let address = loop {
                    std::thread::park();
                    match ADDRESS.load(Ordering::Acquire) {
                        0 => {}
                        address => break address,
                    }
                };
                let report = sumi_core::crashlog::Report {
                    program: "sumi",
                    thread: "(unknown)",
                    message: &format!(
                        "unhandled exception 0x{CODE:08X} (stack overflow) at 0x{address:X}"
                    ),
                    location: "",
                    backtrace: "",
                };
                let _ = sumi_core::crashlog::write(
                    &sumi_core::crashlog::log_dir(),
                    &report,
                    std::time::SystemTime::now(),
                );
                WRITTEN.store(true, Ordering::Release);
            });
        if let Ok(thread) = watcher {
            let _ = WATCHER.set(thread.thread().clone());
        }
    }

    /// Called on the crashed thread: no allocation, no locks, little stack.
    pub fn hand_over(address: usize) {
        let Some(watcher) = WATCHER.get() else {
            return;
        };
        ADDRESS.store(address.max(1), Ordering::Release);
        watcher.unpark();
        // Bounded: the log is worth a moment, not a process that hangs.
        for _ in 0..300 {
            if WRITTEN.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// On Windows, use Direct3D 12 (falling back to OpenGL) instead of letting
/// wgpu try Vulkan first: some Vulkan drivers crash during start-up
/// (seen as 0xC0000005 before the window appears). `WGPU_BACKEND` still
/// overrides this.
fn wgpu_options() -> eframe::WgpuConfiguration {
    #[allow(unused_mut, reason = "only modified on Windows")]
    let mut config = eframe::WgpuConfiguration::default();
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none()
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(create) = &mut config.wgpu_setup
    {
        create.instance_descriptor.backends =
            eframe::wgpu::Backends::DX12 | eframe::wgpu::Backends::GL;
    }
    config
}

#[cfg(test)]
mod tests {
    use super::files_from_args;

    #[test]
    fn command_line_files_skip_options_and_become_absolute() {
        let picture = if cfg!(windows) {
            r"C:\pictures\cat.sai2"
        } else {
            "/pictures/cat.sai2"
        };
        let args = [
            "--attach",
            "-v",
            if cfg!(windows) { "/safe" } else { "--safe" },
            picture,
            "relative.psd",
            "",
        ]
        .map(std::ffi::OsString::from);
        let files = files_from_args(args.into_iter());
        assert_eq!(files.len(), 2);
        assert_eq!(files[0], std::path::PathBuf::from(picture));
        assert!(files[1].is_absolute() && files[1].ends_with("relative.psd"));
    }

    /// UC-19: this test starts itself again as a child that overflows its
    /// stack, and looks for the log the child must leave. The child's
    /// LOCALAPPDATA is a temporary folder.
    #[cfg(windows)]
    #[test]
    fn a_stack_overflow_leaves_a_crash_log() {
        const CHILD: &str = "SUMI_TEST_OVERFLOW";
        #[allow(unconditional_recursion)]
        fn deeper(n: u64) -> u64 {
            let block = std::hint::black_box([n; 64]);
            deeper(n + 1) + block[(n % 64) as usize]
        }
        if std::env::var_os(CHILD).is_some() {
            super::log_unhandled_exceptions();
            println!("{}", deeper(0));
            return;
        }
        let dir = crate::settings_file::tests::TempDir::new("overflow");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::a_stack_overflow_leaves_a_crash_log"])
            .env(CHILD, "1")
            .env("LOCALAPPDATA", &dir.0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success());
        let logs = dir.0.join("sumi").join("logs");
        let text: String = std::fs::read_dir(&logs)
            .expect("a log folder")
            .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
            .collect();
        assert!(text.contains("0xC00000FD"), "{text}");
    }
}
