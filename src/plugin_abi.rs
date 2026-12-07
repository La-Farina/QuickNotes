#![allow(dead_code)]
// QuickNotes Rust plugin ABI v1. This file is compiled both in the host and in
// each opt-in Rust plugin. It only uses std, so plugins can be built with rustc.
// This is an FFI boundary, not a sandbox: enable only code that you trust.
use std::ffi::{c_char, c_void, CString};

pub type RawCallback = unsafe extern "C" fn(*const Api, *mut c_void);
pub type RawDrop = unsafe extern "C" fn(*mut c_void);

// ABI v1 append-only extensions: existing ShowStats plugins keep working.
pub type RawVisit = unsafe extern "C" fn(*const u8, usize, u32, *mut c_void);
pub type RawFileCallback = unsafe extern "C" fn(*const Api, *mut c_void, *const c_char) -> bool;
#[repr(C)]
pub struct RawRichSpan { pub data: *const u8, pub length: usize, pub style: u32 }
#[derive(Clone, Debug)]
pub struct RichRun { pub text: String, pub style: u32 }
pub mod style {
    pub const BOLD: u32 = 1;
    pub const ITALIC: u32 = 2;
    pub const UNDERLINE: u32 = 4;
    pub const STRIKE: u32 = 8;
    pub const HEADING1: u32 = 16;
    pub const HEADING2: u32 = 32;
    pub const BLUE: u32 = 64;
    pub const RED: u32 = 128;
    pub const HIGHLIGHT: u32 = 256;
}


#[repr(C)]
pub struct Api {
    pub version: u32,
    pub host: *mut c_void,
    pub register_command: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, RawCallback, *mut c_void, RawDrop) -> bool,
    pub register_event: unsafe extern "C" fn(*mut c_void, *const c_char, RawCallback, *mut c_void, RawDrop) -> bool,
    pub add_button: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char, *const c_char) -> bool,
    pub insert_text: unsafe extern "C" fn(*mut c_void, *const c_char) -> bool,
    pub label: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char) -> bool,
    pub remove_widget: unsafe extern "C" fn(*mut c_void, *const c_char) -> bool,
    pub slot_visible: unsafe extern "C" fn(*mut c_void, *const c_char) -> bool,
    pub set_slot_visible: unsafe extern "C" fn(*mut c_void, *const c_char, bool) -> bool,
    pub css: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> bool,
    pub timer_start: unsafe extern "C" fn(*mut c_void, *const c_char, u32, RawCallback, *mut c_void, RawDrop) -> bool,
    pub timer_stop: unsafe extern "C" fn(*mut c_void, *const c_char) -> bool,
    pub frames_enable: unsafe extern "C" fn(*mut c_void, bool),
    pub frames_fps: unsafe extern "C" fn(*mut c_void) -> f64,
    pub status: unsafe extern "C" fn(*mut c_void, *const c_char),
    pub line_count: unsafe extern "C" fn(*mut c_void) -> i32,
    pub set_setting: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> bool,
    pub format_text: unsafe extern "C" fn(*mut c_void, u32, u32) -> bool,
    pub visit_document: unsafe extern "C" fn(*mut c_void, RawVisit, *mut c_void) -> bool,
    pub replace_document: unsafe extern "C" fn(*mut c_void, *const RawRichSpan, usize) -> bool,
    pub register_file_format: unsafe extern "C" fn(*mut c_void, *const c_char, RawFileCallback, RawFileCallback, *mut c_void, RawDrop) -> bool,
}

#[derive(Clone, Copy)]
pub struct Editor { api: *const Api }

impl Editor {
    /// # Safety
    /// `api` must point to a live ABI v1 host API and must not outlive QuickNotes.
    pub unsafe fn from_raw(api: *const Api) -> Self { Self { api } }
    fn a(&self) -> &Api { unsafe { &*self.api } }
    fn s(value: &str) -> Option<CString> { CString::new(value).ok() }

    pub fn command(&self, id: &str, shortcut: &str, callback: fn(&Editor)) -> bool {
        let (Some(id), Some(shortcut)) = (Self::s(id), Self::s(shortcut)) else { return false; };
        let boxed = Box::into_raw(Box::new(callback)).cast();
        let ok = unsafe { (self.a().register_command)(self.a().host, id.as_ptr(), shortcut.as_ptr(), trampoline, boxed, release) };
        if !ok { unsafe { release(boxed); } }
        ok
    }

    pub fn on(&self, event: &str, callback: fn(&Editor)) -> bool {
        let Some(event) = Self::s(event) else { return false; };
        let boxed = Box::into_raw(Box::new(callback)).cast();
        let ok = unsafe { (self.a().register_event)(self.a().host, event.as_ptr(), trampoline, boxed, release) };
        if !ok { unsafe { release(boxed); } }
        ok
    }

    pub fn button(&self, slot: &str, id: &str, caption: &str, command: &str) -> bool {
        let (Some(slot), Some(id), Some(caption), Some(command)) =
            (Self::s(slot), Self::s(id), Self::s(caption), Self::s(command)) else { return false; };
        unsafe { (self.a().add_button)(self.a().host, slot.as_ptr(), id.as_ptr(), caption.as_ptr(), command.as_ptr()) }
    }

    pub fn insert(&self, text: &str) -> bool {
        let Some(text) = Self::s(text) else { return false; };
        unsafe { (self.a().insert_text)(self.a().host, text.as_ptr()) }
    }

    pub fn label(&self, slot: &str, id: &str, text: &str) -> bool {
        let (Some(slot), Some(id), Some(text)) = (Self::s(slot), Self::s(id), Self::s(text)) else { return false; };
        unsafe { (self.a().label)(self.a().host, slot.as_ptr(), id.as_ptr(), text.as_ptr()) }
    }

    pub fn remove(&self, id: &str) -> bool {
        let Some(id) = Self::s(id) else { return false; };
        unsafe { (self.a().remove_widget)(self.a().host, id.as_ptr()) }
    }

    pub fn visible(&self, slot: &str) -> bool {
        let Some(slot) = Self::s(slot) else { return false; };
        unsafe { (self.a().slot_visible)(self.a().host, slot.as_ptr()) }
    }

    pub fn show(&self, slot: &str, visible: bool) -> bool {
        let Some(slot) = Self::s(slot) else { return false; };
        unsafe { (self.a().set_slot_visible)(self.a().host, slot.as_ptr(), visible) }
    }

    pub fn css(&self, plugin: &str, code: &str) -> bool {
        let (Some(plugin), Some(code)) = (Self::s(plugin), Self::s(code)) else { return false; };
        unsafe { (self.a().css)(self.a().host, plugin.as_ptr(), code.as_ptr()) }
    }

    pub fn timer(&self, id: &str, millis: u32, callback: fn(&Editor)) -> bool {
        let Some(id) = Self::s(id) else { return false; };
        let boxed = Box::into_raw(Box::new(callback)).cast();
        let ok = unsafe { (self.a().timer_start)(self.a().host, id.as_ptr(), millis, trampoline, boxed, release) };
        if !ok { unsafe { release(boxed); } }
        ok
    }

    pub fn stop_timer(&self, id: &str) -> bool {
        let Some(id) = Self::s(id) else { return false; };
        unsafe { (self.a().timer_stop)(self.a().host, id.as_ptr()) }
    }

    /// GTK frame-clock update callbacks, NOT guaranteed rendered/displayed frames.
    pub fn track_frames(&self, enabled: bool) { unsafe { (self.a().frames_enable)(self.a().host, enabled); } }
    pub fn frame_fps(&self) -> f64 { unsafe { (self.a().frames_fps)(self.a().host) } }
    pub fn status(&self, text: &str) {
        if let Some(text) = Self::s(text) { unsafe { (self.a().status)(self.a().host, text.as_ptr()); } }
    }
    pub fn line_count(&self) -> i32 { unsafe { (self.a().line_count)(self.a().host) } }
    pub fn set(&self, path: &str, value: &str) -> bool {
        let (Some(path), Some(value)) = (Self::s(path), Self::s(value)) else { return false; };
        unsafe { (self.a().set_setting)(self.a().host, path.as_ptr(), value.as_ptr()) }
    }
    pub fn format(&self, mask: u32, mode: u32) -> bool {
        unsafe { (self.a().format_text)(self.a().host, mask, mode) }
    }
    pub fn document(&self) -> Option<Vec<RichRun>> {
        unsafe extern "C" fn collect(data: *const u8, len: usize, style: u32, userdata: *mut c_void) {
            if userdata.is_null() || (len != 0 && data.is_null()) { return; }
            let runs = &mut *(userdata as *mut Vec<RichRun>);
            let bytes = if len == 0 { &[][..] } else { std::slice::from_raw_parts(data, len) };
            if let Ok(text) = std::str::from_utf8(bytes) {
                runs.push(RichRun { text: text.to_owned(), style });
            }
        }
        let mut runs: Vec<RichRun> = Vec::new();
        let ok = unsafe { (self.a().visit_document)(self.a().host, collect, (&mut runs as *mut Vec<RichRun>).cast()) };
        ok.then_some(runs)
    }
    pub fn replace_document(&self, runs: &[RichRun]) -> bool {
        let raw: Vec<RawRichSpan> = runs.iter().map(|run| RawRichSpan {
            data: run.text.as_ptr(), length: run.text.len(), style: run.style,
        }).collect();
        unsafe { (self.a().replace_document)(self.a().host, raw.as_ptr(), raw.len()) }
    }
    pub fn file_format(&self, ext: &str, load: fn(&Editor, &str) -> bool, save: fn(&Editor, &str) -> bool) -> bool {
        let Some(ext) = Self::s(ext) else { return false; };
        let data = Box::into_raw(Box::new((load, save))).cast();
        let ok = unsafe {
            (self.a().register_file_format)(self.a().host, ext.as_ptr(), file_load, file_save, data, file_release)
        };
        if !ok { unsafe { file_release(data); } }
        ok
    }

}

// Rust callback type and allocation remain fully inside the plugin library.
// The host only retains an opaque pointer and the C-ABI trampoline/drop fn.
unsafe extern "C" fn trampoline(api: *const Api, data: *mut c_void) {
    let run = *(data as *const fn(&Editor));
    let editor = Editor::from_raw(api);
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&editor))).is_err() {
        eprintln!("[QuickNotes plugin] callback panicked");
    }
}
unsafe extern "C" fn release(data: *mut c_void) { drop(Box::from_raw(data as *mut fn(&Editor))); }


unsafe extern "C" fn file_load(api: *const Api, data: *mut c_void, path: *const c_char) -> bool {
    if path.is_null() { return false; }
    let (load, _) = *(data as *const (fn(&Editor, &str) -> bool, fn(&Editor, &str) -> bool));
    let Ok(path) = std::ffi::CStr::from_ptr(path).to_str() else { return false; };
    let ed = Editor::from_raw(api);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load(&ed, path))).unwrap_or(false)
}
unsafe extern "C" fn file_save(api: *const Api, data: *mut c_void, path: *const c_char) -> bool {
    if path.is_null() { return false; }
    let (_, save) = *(data as *const (fn(&Editor, &str) -> bool, fn(&Editor, &str) -> bool));
    let Ok(path) = std::ffi::CStr::from_ptr(path).to_str() else { return false; };
    let ed = Editor::from_raw(api);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| save(&ed, path))).unwrap_or(false)
}
unsafe extern "C" fn file_release(data: *mut c_void) {
    drop(Box::from_raw(data as *mut (fn(&Editor, &str) -> bool, fn(&Editor, &str) -> bool)));
}
