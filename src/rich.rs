// Generic styled-text primitives for optional native plugins.
// This module contains no Word/DOCX awareness. No GTK text tags are allocated
// until a plugin requests formatting or imports a styled document.
use crate::app::Host;
use crate::plugin_abi::{RawRichSpan, RawVisit};
use gtk::prelude::*;
use std::ffi::c_void;

pub const BOLD: u32 = 1;
pub const ITALIC: u32 = 2;
pub const UNDERLINE: u32 = 4;
pub const STRIKE: u32 = 8;
pub const H1: u32 = 16;
pub const H2: u32 = 32;
pub const BLUE: u32 = 64;
pub const RED: u32 = 128;
pub const HIGHLIGHT: u32 = 256;
const ALL: u32 = 511;
const STYLES: [(u32, &str); 9] = [
    (BOLD, "mde-rich-bold"), (ITALIC, "mde-rich-italic"),
    (UNDERLINE, "mde-rich-underline"), (STRIKE, "mde-rich-strike"),
    (H1, "mde-rich-h1"), (H2, "mde-rich-h2"),
    (BLUE, "mde-rich-blue"), (RED, "mde-rich-red"),
    (HIGHLIGHT, "mde-rich-highlight"),
];

fn ensure_tags(buffer: &gtk::TextBuffer) {
    let t = buffer.tag_table();
    if t.lookup("mde-rich-bold").is_none() {
        let _ = buffer.create_tag(Some("mde-rich-bold"), &[("weight", &700i32)]);
        let _ = buffer.create_tag(Some("mde-rich-italic"), &[("style", &gtk::pango::Style::Italic)]);
        let _ = buffer.create_tag(Some("mde-rich-underline"), &[("underline", &gtk::pango::Underline::Single)]);
        let _ = buffer.create_tag(Some("mde-rich-strike"), &[("strikethrough", &true)]);
        let _ = buffer.create_tag(Some("mde-rich-h1"), &[("font", &"Sans Bold 22")]);
        let _ = buffer.create_tag(Some("mde-rich-h2"), &[("font", &"Sans Bold 16")]);
        let _ = buffer.create_tag(Some("mde-rich-blue"), &[("foreground", &"#2563eb")]);
        let _ = buffer.create_tag(Some("mde-rich-red"), &[("foreground", &"#c62828")]);
        let _ = buffer.create_tag(Some("mde-rich-highlight"), &[("background", &"#fff19c")]);
    }
}

fn flags_at(buffer: &gtk::TextBuffer, at: &gtk::TextIter) -> u32 {
    let t = buffer.tag_table();
    let mut flags = 0;
    for (flag, name) in STYLES {
        if let Some(tag) = t.lookup(name) {
            if at.has_tag(&tag) { flags |= flag; }
        }
    }
    flags
}

// Mode 0 toggle, 1 enable, 2 remove. A heading applies to the whole current
// paragraph if no selection exists; inline styles require a selection.
pub unsafe extern "C" fn format_range(ctx: *mut c_void, mask: u32, mode: u32) -> bool {
    let Some(host) = (ctx as *const Host).as_ref() else { return false; };
    if mask == 0 || mask & !ALL != 0 || mode > 2 { return false; }
    let buffer = &host.buffer;
    ensure_tags(buffer);
    let (start, end) = if let Some(bounds) = buffer.selection_bounds() {
        bounds
    } else if (mask & (H1 | H2)) != 0 {
        let mut start = buffer.iter_at_offset(buffer.cursor_position());
        start.set_line_offset(0);
        let mut end = start.clone();
        end.forward_to_line_end();
        (start, end)
    } else {
        host.set_status("Select text first to apply character formatting");
        return false;
    };
    if start.offset() == end.offset() { return false; }
    buffer.begin_user_action();
    let currently = flags_at(buffer, &start);
    for (flag, name) in STYLES {
        if mask & flag == 0 { continue; }
        let do_apply = match mode { 0 => currently & flag == 0, 1 => true, _ => false };
        if do_apply {
            // Avoid conflicting heading or foreground colors.
            if flag == H1 { buffer.remove_tag_by_name("mde-rich-h2", &start, &end); }
            if flag == H2 { buffer.remove_tag_by_name("mde-rich-h1", &start, &end); }
            if flag == BLUE { buffer.remove_tag_by_name("mde-rich-red", &start, &end); }
            if flag == RED { buffer.remove_tag_by_name("mde-rich-blue", &start, &end); }
            buffer.apply_tag_by_name(name, &start, &end);
        } else {
            buffer.remove_tag_by_name(name, &start, &end);
        }
    }
    buffer.end_user_action();
    buffer.set_modified(true); // GTK undo tracks text edits, not tag operations.
    host.update_title();
    true
}

pub unsafe extern "C" fn visit_document(ctx: *mut c_void, visitor: RawVisit, userdata: *mut c_void) -> bool {
    let Some(host) = (ctx as *const Host).as_ref() else { return false; };
    let b = &host.buffer;
    let end = b.end_iter();
    let mut at = b.start_iter();
    while at.offset() < end.offset() {
        let mut next = at.clone();
        next.forward_to_tag_toggle(None::<&gtk::TextTag>);
        if next.offset() <= at.offset() { next.forward_char(); }
        if next.offset() <= at.offset() { return false; }
        let text = b.text(&at, &next, false);
        let flags = flags_at(b, &at);
        visitor(text.as_bytes().as_ptr(), text.len(), flags, userdata);
        at = next;
    }
    true
}

pub unsafe extern "C" fn replace_document(ctx: *mut c_void, spans: *const RawRichSpan, count: usize) -> bool {
    let Some(host) = (ctx as *const Host).as_ref() else { return false; };
    if count > 100_000 || (count != 0 && spans.is_null()) { return false; }
    let spans: &[RawRichSpan] = if count == 0 { &[] } else { std::slice::from_raw_parts(spans, count) };
    let mut total = 0usize;
    let mut validated = Vec::with_capacity(count);
    for span in spans {
        if span.length > 8 * 1024 * 1024 || (span.length != 0 && span.data.is_null()) || span.style & !ALL != 0 { return false; }
        total = match total.checked_add(span.length) { Some(n) if n <= 8 * 1024 * 1024 => n, _ => return false };
        let data: &[u8] = if span.length == 0 { &[] } else { std::slice::from_raw_parts(span.data, span.length) };
        let Ok(text) = std::str::from_utf8(data) else { return false; };
        validated.push((text, span.style));
    }
    let b = &host.buffer;
    ensure_tags(b);
    b.set_text("");
    for (text, flags) in validated {
        let mut iter = b.end_iter();
        let table = b.tag_table();
        let tags: Vec<gtk::TextTag> = STYLES.iter()
            .filter(|(bit, _)| flags & bit != 0)
            .filter_map(|(_, name)| table.lookup(name)).collect();
        let refs: Vec<&gtk::TextTag> = tags.iter().collect();
        if refs.is_empty() { b.insert(&mut iter, text); }
        else { b.insert_with_tags(&mut iter, text, &refs); }
    }
    b.set_modified(false);
    host.update_title();
    true
}
