use crate::app::Host;
use crate::config::Plugin;
use crate::plugin_abi::{Api, RawCallback, RawDrop};
use gtk::glib;
use gtk::prelude::*;
use libloading::Library;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

pub struct Callback {
    run: RawCallback,
    data: *mut c_void,
    destroy: RawDrop,
}
impl Drop for Callback { fn drop(&mut self) { unsafe { (self.destroy)(self.data); } } }
impl Callback { pub fn call(&self, api: *const Api) { unsafe { (self.run)(api, self.data); } } }

#[derive(Default)]
struct FrameCounter { first: i64, ticks: u32, fps: f64 }

#[derive(Default)]
pub struct Runtime {
    pub api: Option<Box<Api>>,
    libraries: Vec<Library>,
    commands: HashMap<String, Rc<Callback>>,
    formats: HashMap<String, Rc<FormatHandler>>,
    events: HashMap<String, Vec<Rc<Callback>>>,
    timers: HashMap<String, glib::SourceId>,
    tick_id: Option<gtk::TickCallbackId>,
    frame: Rc<RefCell<FrameCounter>>,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        for (_, timer) in self.timers.drain() { timer.remove(); }
        if let Some(id) = self.tick_id.take() { id.remove(); }
        self.formats.clear(); // drop format callbacks before unloading their libraries
        self.commands.clear();
        self.events.clear(); // Releases callbacks before unloading plugin code.
        self.api.take();
        // Native Rust plugins can own thread-local objects with destructors.
        // Never dlclose them before process exit (those destructors may run later).
        for lib in self.libraries.drain(..) { std::mem::forget(lib); }
    }
}
impl Runtime {
    pub fn file_handler(&self, ext: &str) -> Option<Rc<FormatHandler>> {
        self.formats.get(&ext.to_ascii_lowercase()).cloned()
    }
    pub fn invoke(&self, name: &str) -> Option<Rc<Callback>> { self.commands.get(name).cloned() }
    pub fn event_callbacks(&self, name: &str) -> Vec<Rc<Callback>> { self.events.get(name).cloned().unwrap_or_default() }
    pub fn has_event(&self, name: &str) -> bool { self.events.contains_key(name) }
    pub fn api_ptr(&self) -> *const Api { self.api.as_deref().map_or(std::ptr::null(), |a| a as *const Api) }
}

fn argument(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() { return None; }
    // All callers are compiled plugins using SDK-provided CString args.
    unsafe { CStr::from_ptr(ptr) }.to_str().ok().map(str::to_owned)
}

unsafe fn get_host<'a>(ctx: *mut c_void) -> Option<&'a Host> {
    (ctx as *const Host).as_ref()
}

// Native command callbacks may install new commands/timers, so never call
// plugin code while holding a RefCell borrow of Runtime.
unsafe extern "C" fn command(ctx: *mut c_void, id: *const c_char, shortcut: *const c_char, run: RawCallback, data: *mut c_void, destroy: RawDrop) -> bool {
    let (Some(host), Some(id), Some(shortcut)) = (get_host(ctx), argument(id), argument(shortcut)) else { return false; };
    if id.len() < 3 || id.len() > 100 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') { return false; }
    if host.actions.borrow().contains_key(&id) { return false; }
    host.native.borrow_mut().commands.insert(id.clone(), Rc::new(Callback { run, data, destroy }));
    // install_action is defined for Rc<Host>; convert borrowed Host back to a
    // temporary Rc without changing its lifetime externally.
    let ptr = host as *const Host;
    Rc::increment_strong_count(ptr);
    let handle = Rc::from_raw(ptr);
    handle.install_action(&id, Some(&shortcut));
    drop(handle);
    true
}

unsafe extern "C" fn register_event(ctx: *mut c_void, name: *const c_char, run: RawCallback, data: *mut c_void, destroy: RawDrop) -> bool {
    let (Some(host), Some(name)) = (get_host(ctx), argument(name)) else { return false; };
    if !matches!(name.as_str(), "startup" | "change" | "open" | "save") { return false; }
    host.native.borrow_mut().events.entry(name).or_default().push(Rc::new(Callback { run, data, destroy }));
    true
}
unsafe extern "C" fn add_button(ctx: *mut c_void, slot: *const c_char, id: *const c_char, caption: *const c_char, command: *const c_char) -> bool {
    let (Some(host), Some(slot), Some(id), Some(caption), Some(command)) = (get_host(ctx), argument(slot), argument(id), argument(caption), argument(command)) else { return false; };
    let ptr = host as *const Host;
    Rc::increment_strong_count(ptr);
    let handle = Rc::from_raw(ptr);
    let result = handle.add_button(&slot, &id, &caption, &command).is_ok();
    drop(handle);
    result
}
unsafe extern "C" fn insert_text(ctx: *mut c_void, text: *const c_char) -> bool {
    let (Some(host), Some(text)) = (get_host(ctx), argument(text)) else { return false; };
    host.buffer.begin_user_action();
    host.buffer.insert_at_cursor(&text);
    host.buffer.end_user_action();
    true
}

unsafe extern "C" fn label(ctx: *mut c_void, slot: *const c_char, id: *const c_char, text: *const c_char) -> bool {
    let (Some(host), Some(slot), Some(id), Some(text)) = (get_host(ctx), argument(slot), argument(id), argument(text)) else { return false; };
    host.add_label(&slot, &id, &text).is_ok()
}
unsafe extern "C" fn remove_widget(ctx: *mut c_void, id: *const c_char) -> bool {
    let (Some(host), Some(id)) = (get_host(ctx), argument(id)) else { return false; };
    host.remove_widget(&id)
}
unsafe extern "C" fn slot_visible(ctx: *mut c_void, slot: *const c_char) -> bool {
    let (Some(host), Some(slot)) = (get_host(ctx), argument(slot)) else { return false; };
    match slot.as_str() {
        "header" => host.header.is_visible(),
        "statusbar" => host.statusbar.is_visible(),
        other => host.slots.get(other).is_some_and(|w| w.is_visible()),
    }
}
unsafe extern "C" fn set_slot_visible(ctx: *mut c_void, slot: *const c_char, visible: bool) -> bool {
    let (Some(host), Some(slot)) = (get_host(ctx), argument(slot)) else { return false; };
    host.set_slot_visible(&slot, visible).is_ok()
}
unsafe extern "C" fn css(ctx: *mut c_void, name: *const c_char, code: *const c_char) -> bool {
    let (Some(host), Some(name), Some(code)) = (get_host(ctx), argument(name), argument(code)) else { return false; };
    host.set_plugin_css(&name, code).is_ok()
}
unsafe extern "C" fn timer_start(ctx: *mut c_void, id: *const c_char, millis: u32, run: RawCallback, data: *mut c_void, destroy: RawDrop) -> bool {
    let (Some(host), Some(id)) = (get_host(ctx), argument(id)) else { return false; };
    if id.is_empty() || id.len() > 120 || !(100..=60000).contains(&millis) { return false; }
    let ptr = host as *const Host;
    Rc::increment_strong_count(ptr);
    let handle = Rc::from_raw(ptr);
    let weak = Rc::downgrade(&handle);
    drop(handle);
    let callback = Rc::new(Callback { run, data, destroy });
    let source = glib::timeout_add_local(Duration::from_millis(millis.into()), move || {
        if let Some(host) = weak.upgrade() {
            let ptr = host.native.borrow().api_ptr();
            if !ptr.is_null() { callback.call(ptr); }
            glib::ControlFlow::Continue
        } else { glib::ControlFlow::Break }
    });
    if let Some(old) = host.native.borrow_mut().timers.insert(id, source) { old.remove(); }
    true
}
unsafe extern "C" fn timer_stop(ctx: *mut c_void, id: *const c_char) -> bool {
    let (Some(host), Some(id)) = (get_host(ctx), argument(id)) else { return false; };
    let old = host.native.borrow_mut().timers.remove(&id);
    if let Some(old) = old { old.remove(); true } else { false }
}
unsafe extern "C" fn frames_enable(ctx: *mut c_void, enabled: bool) {
    let Some(host) = get_host(ctx) else { return; };
    if enabled {
        let mut runtime = host.native.borrow_mut();
        if runtime.tick_id.is_some() { return; }
        *runtime.frame.borrow_mut() = FrameCounter::default();
        let frame = runtime.frame.clone();
        runtime.tick_id = Some(host.window.add_tick_callback(move |_, clock| {
            let mut sample = frame.borrow_mut();
            let now = clock.frame_time();
            if sample.first == 0 { sample.first = now; }
            sample.ticks += 1;
            let elapsed = now - sample.first;
            if elapsed >= 1_000_000 {
                sample.fps = sample.ticks as f64 * 1_000_000.0 / elapsed as f64;
                sample.first = now;
                sample.ticks = 0;
            }
            glib::ControlFlow::Continue
        }));
    } else {
        let mut runtime = host.native.borrow_mut();
        if let Some(id) = runtime.tick_id.take() { id.remove(); }
        *runtime.frame.borrow_mut() = FrameCounter::default();
    }
}
unsafe extern "C" fn frames_fps(ctx: *mut c_void) -> f64 {
    get_host(ctx).map_or(0.0, |h| h.native.borrow().frame.borrow().fps)
}
unsafe extern "C" fn status(ctx: *mut c_void, message: *const c_char) {
    if let (Some(host), Some(message)) = (get_host(ctx), argument(message)) { host.set_status(message); }
}
unsafe extern "C" fn line_count(ctx: *mut c_void) -> i32 {
    get_host(ctx).map_or(0, |host| host.buffer.line_count())
}
unsafe extern "C" fn set_setting(ctx: *mut c_void, path: *const c_char, value: *const c_char) -> bool {
    let (Some(host), Some(path), Some(value)) = (get_host(ctx), argument(path), argument(value)) else { return false; };
    {
        let mut c = host.config.borrow_mut();
        match path.as_str() {
            "window.title" => c.window.title = value,
            "editor.font_family" => c.editor.font_family = value,
            "editor.font_size" => match value.parse::<u32>() { Ok(n) if (6..=72).contains(&n) => c.editor.font_size = n, _ => return false },
            "editor.tab_width" => match value.parse::<u32>() { Ok(n) if (1..=16).contains(&n) => c.editor.tab_width = n, _ => return false },
            "editor.margin" => match value.parse::<i32>() { Ok(n) if (0..=200).contains(&n) => c.editor.margin = n, _ => return false },
            "editor.wrap" => match value.parse::<bool>() { Ok(n) => c.editor.wrap = n, _ => return false },
            "ui.header" => match value.parse::<bool>() { Ok(n) => c.ui.header = n, _ => return false },
            "ui.statusbar" => match value.parse::<bool>() { Ok(n) => c.ui.statusbar = n, _ => return false },
            "theme.background" => c.theme.background = value,
            "theme.text" => c.theme.text = value,
            "theme.caret" => c.theme.caret = value,
            "theme.selection" => c.theme.selection = value,
            "theme.selection_text" => c.theme.selection_text = value,
            "theme.bar" => c.theme.bar = value,
            "theme.status" => c.theme.status = value,
            "theme.accent" => c.theme.accent = value,
            "theme.custom_css" => c.theme.custom_css = value,
            _ => return false,
        }
    }
    host.apply_settings(); host.update_title();
    true
}


// Format handlers are opt-in. Word/DOCX parsing is supplied by plugin code,
// never by the core. Callbacks run on the GTK/UI thread and are not sandboxed.
pub struct FormatHandler {
    open: crate::plugin_abi::RawFileCallback,
    save: crate::plugin_abi::RawFileCallback,
    data: *mut c_void,
    destroy: RawDrop,
}
impl Drop for FormatHandler { fn drop(&mut self) { unsafe { (self.destroy)(self.data); } } }
impl FormatHandler {
    pub fn run(&self, api: *const Api, path: &std::path::Path, saving: bool) -> bool {
        let Some(path) = path.to_str().and_then(|s| std::ffi::CString::new(s).ok()) else { return false; };
        unsafe {
            (if saving { self.save } else { self.open })(api, self.data, path.as_ptr())
        }
    }
}
unsafe extern "C" fn register_file_format(
    ctx: *mut c_void, extension: *const c_char,
    open: crate::plugin_abi::RawFileCallback,
    save: crate::plugin_abi::RawFileCallback,
    data: *mut c_void, destroy: RawDrop,
) -> bool {
    let (Some(host), Some(extension)) = (get_host(ctx), argument(extension)) else { return false; };
    if extension.is_empty() || extension.len() > 12 || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) { return false; }
    let key = extension.to_ascii_lowercase();
    let mut runtime = host.native.borrow_mut();
    if runtime.formats.contains_key(&key) { return false; }
    runtime.formats.insert(key, Rc::new(FormatHandler { open, save, data, destroy }));
    true
}

fn api_for(host: &Rc<Host>) -> Api {
    Api {
        version: 1, host: Rc::as_ptr(host) as *mut c_void,
        register_command: command, register_event, add_button, insert_text, label, remove_widget,
        slot_visible, set_slot_visible, css, timer_start, timer_stop,
        frames_enable, frames_fps, status, line_count, set_setting,
        format_text: crate::rich::format_range,
        visit_document: crate::rich::visit_document,
        replace_document: crate::rich::replace_document, register_file_format,
    }
}

fn cache_dir() -> PathBuf {
    let root = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."));
    root.join("quicknotes").join("rust-plugins")
}
fn rust_source(user: &str) -> String {
    format!("mod quicknotes {{\n{}\n}}\nmod plugin {{\nuse super::quicknotes;\n{}\n}}\n#[no_mangle]\npub unsafe extern \"C\" fn quicknotes_plugin_init(api: *const quicknotes::Api) -> bool {{\n if api.is_null() || (*api).version != 1 {{return false;}}\n let editor = quicknotes::Editor::from_raw(api);\n std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plugin::init(&editor))).is_ok()\n}}\n", include_str!("plugin_abi.rs"), user)
}
fn compile_plugin(name: &str, code: &str) -> Result<PathBuf, String> {
    if code.len() > 512 * 1024 { return Err("plugin code exceeds 512 KiB".into()); }
    let source = rust_source(code);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    std::env::consts::ARCH.hash(&mut hasher);
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    let hash = hasher.finish();
    let slug: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(50).collect();
    if slug.is_empty() { return Err("plugin name has no safe filename characters".into()); }
    let cache = cache_dir();
    fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let output = cache.join(format!("{slug}-{hash:016x}.so"));
    if output.is_file() { return Ok(output); }
    let pid = std::process::id();
    let src = cache.join(format!("{slug}-{hash:016x}-{pid}.rs"));
    let tmp = cache.join(format!("{slug}-{hash:016x}-{pid}.tmp.so"));
    fs::write(&src, source).map_err(|e| e.to_string())?;
    let result = std::process::Command::new("rustc")
        .arg("--edition=2021").arg("--crate-type=cdylib")
        .arg("--crate-name").arg("quicknotes_plugin")
        .arg("-C").arg("opt-level=s")
        .arg("-C").arg("debuginfo=0")
        .arg("-C").arg("strip=symbols")
        .arg("-o").arg(&tmp).arg(&src).output();
    let _ = fs::remove_file(&src);
    match result {
        Ok(result) if result.status.success() => {
            fs::rename(&tmp, &output).map_err(|e| format!("{}: {e}", output.display()))?;
            Ok(output)
        }
        Ok(result) => {
            let _ = fs::remove_file(&tmp);
            Err(format!("rustc failed for {name}:\n{}", String::from_utf8_lossy(&result.stderr)))
        }
        Err(err) => Err(format!("cannot run rustc for plugin {name}: {err}. Install dev-lang/rust-bin.")),
    }
}

pub fn load(host: &Rc<Host>) {
    let mut enabled: Vec<(String, Plugin)> = host.config.borrow().plugins.iter()
        .filter(|(_, p)| p.enabled && !p.code.trim().is_empty())
        .map(|(name, p)| (name.clone(), p.clone())).collect();
    enabled.sort_by(|(a, x), (b, y)| x.order.cmp(&y.order).then_with(|| a.cmp(b)));
    if enabled.is_empty() { return; }
    host.native.borrow_mut().api = Some(Box::new(api_for(host)));
    for (name, spec) in enabled {
        let result = (|| -> Result<(), String> {
            let path = compile_plugin(&name, &spec.code)?;
            let lib = unsafe { Library::new(&path).map_err(|e| format!("{}: {e}", path.display()))? };
            let init = unsafe {
                *lib.get::<unsafe extern "C" fn(*const Api) -> bool>(b"quicknotes_plugin_init\0")
                    .map_err(|e| format!("{}: {e}", path.display()))?
            };
            // Store before invoking plugin, because its callbacks may fire later.
            host.native.borrow_mut().libraries.push(lib);
            let ptr = host.native.borrow().api_ptr();
            if !unsafe { init(ptr) } { return Err("plugin initialization failed".into()); }
            Ok(())
        })();
        match result {
            Ok(()) => eprintln!("[rust-plugin:{name}] ready"),
            Err(err) => { eprintln!("[rust-plugin:{name}] {err}"); host.set_status(format!("Rust plugin {name} failed: {err}")); }
        }
    }
    host.emit("startup");
}
