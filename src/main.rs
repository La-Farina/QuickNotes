mod app;
mod config;
mod plugin_abi;
mod rust_plugins;
mod rich;
use gtk::prelude::*;
use std::path::PathBuf;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

// glibc may retain sizable unused heap pages after the GTK window is built.
// This optional one-shot trim only runs on Linux/glibc and does not limit
// live allocations or impose an unsafe RSS cap.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_idle_heap() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    unsafe { malloc_trim(0); }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_idle_heap() {}

// QUICKNOTES_MEMORY_V3: controlled native GTK4 baselines for RSS measurements.
// This diagnostic intentionally bypasses the Host and Lua plugins.
fn run_memory_probe(mode: String, width: i32, height: i32, trim: bool) {
    let app = gtk::Application::builder()
        .application_id("io.github.quicknotes.MemoryProbe")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .default_width(width)
            .default_height(height)
            .title("QuickNotes GTK4 memory probe")
            .build();
        if mode == "textview" {
            let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
            buffer.set_enable_undo(true);
            buffer.set_max_undo_levels(32);
            let view = gtk::TextView::with_buffer(&buffer);
            view.set_monospace(true);
            view.set_hexpand(true);
            view.set_vexpand(true);
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_hexpand(true);
            scroller.set_vexpand(true);
            scroller.set_child(Some(&view));
            window.set_child(Some(&scroller));
        }
        window.present();
        if trim {
            gtk::glib::timeout_add_local_once(Duration::from_secs(2), trim_idle_heap);
        }
    });
    app.run_with_args(&["quicknotes-memory-probe"]);
}

fn main() {
    let mut config_path = config::default_path();
    let mut open_file: Option<PathBuf> = None;
    let mut memory_probe_mode: Option<String> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--memory-probe" {
            let Some(mode) = args.next() else {
                eprintln!("Usage: quicknotes --memory-probe window|textview");
                std::process::exit(2);
            };
            memory_probe_mode = Some(mode.to_string_lossy().into_owned());
        } else if arg == "--config" {
            let Some(path) = args.next() else {
                eprintln!("Usage: quicknotes [--config FILE] [DOCUMENT]");
                std::process::exit(2);
            };
            config_path = PathBuf::from(path);
        } else if arg == "--help" || arg == "-h" {
            println!("QuickNotes — minimal Rust/GTK4 editor with optional Rust plugins\nUsage: quicknotes [--config FILE] [DOCUMENT]");
            return;
        } else if open_file.is_none() {
            open_file = Some(PathBuf::from(arg));
        } else {
            eprintln!("Usage: quicknotes [--config FILE] [DOCUMENT]");
            std::process::exit(2);
        }
    }

    let config = match config::load_or_create(&config_path) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };
    // Renderer selection must happen before GTK initializes a display.
    // GSK_RENDERER always overrides the config for one-off comparisons.
    // "auto" is backward compatible with the original software_renderer key.
    if std::env::var_os("GSK_RENDERER").is_none() {
        let requested = config.performance.renderer.trim().to_ascii_lowercase();
        if ["cairo", "gl", "opengl", "vulkan"].contains(&requested.as_str()) {
            std::env::set_var("GSK_RENDERER", requested);
        } else if config.performance.software_renderer {
            std::env::set_var("GSK_RENDERER", "cairo");
        }
    }
    // QUICKNOTES_GDK_V4: GDK must see this setting before GTK creates a display.
    // An explicit environment value (including the empty string) wins over
    // the unified config so profiling runs are comparable.
    if std::env::var_os("GDK_DISABLE").is_none() {
        let flags = config.performance.gdk_disable.trim();
        if !flags.is_empty() {
            std::env::set_var("GDK_DISABLE", flags);
        }
    }
    let trim_after_startup = config.performance.trim_idle_heap;
    if let Some(mode) = memory_probe_mode {
        if mode != "window" && mode != "textview" {
            eprintln!("Unknown memory probe mode: {mode}. Use window or textview.");
            std::process::exit(2);
        }
        run_memory_probe(mode, config.window.width, config.window.height, trim_after_startup);
        return;
    }
    // Keeping a normal single-instance application remains the default.
    // For comparison, QUICKNOTES_NON_UNIQUE=1 disables D-Bus instance negotiation.
    let non_unique = !config.performance.single_instance
        || std::env::var_os("QUICKNOTES_NON_UNIQUE").is_some();
    let app = gtk::Application::builder()
        .application_id("io.github.quicknotes.Editor")
        .flags(if non_unique {
            gtk::gio::ApplicationFlags::NON_UNIQUE
        } else {
            gtk::gio::ApplicationFlags::empty()
        })
        .build();
    // Keep the host alive until GTK shuts down; otherwise weak signal hooks
    // would lose their state as soon as the activate callback returned.
    let active_host: Rc<RefCell<Option<Rc<app::Host>>>> = Rc::new(RefCell::new(None));
    let host_slot = active_host.clone();
    app.connect_activate(move |app| {
        if let Some(host) = host_slot.borrow().as_ref() {
            host.window.present();
            return;
        }
        let host = app::Host::new(app, config.clone(), config_path.clone());
        *host_slot.borrow_mut() = Some(host.clone());
        // Diagnostic only: lets the profiler isolate enabled plugin cost.
        if std::env::var_os("QUICKNOTES_DISABLE_PLUGINS").is_none() {
            rust_plugins::load(&host);
        }
        // After font/theme/GDK initialization, return free heap pages to the OS.
        // Scheduled once, so it does not add overhead to the typing path.
        if trim_after_startup {
            gtk::glib::timeout_add_local_once(Duration::from_secs(2), trim_idle_heap);
        }
        if let Some(path) = &open_file {
            host.open_path(path);
        }
    });
    app.connect_shutdown(move |_| {
        active_host.borrow_mut().take();
    });
    // We've handled --config and document arguments ourselves.
    app.run_with_args(&["quicknotes"]);
}
