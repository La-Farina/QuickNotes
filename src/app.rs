use crate::config::{Config, Theme};
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

pub struct Host {
    pub app: gtk::Application,
    pub window: gtk::ApplicationWindow,
    pub text_view: gtk::TextView,
    pub buffer: gtk::TextBuffer,
    pub config: RefCell<Config>,
    pub document_path: RefCell<Option<PathBuf>>,
    pub config_path: PathBuf,
    pub header: gtk::HeaderBar,
    pub statusbar: gtk::Box,
    pub status_label: gtk::Label,
    pub slots: HashMap<&'static str, gtk::Box>,
    pub widgets: RefCell<HashMap<String, gtk::Widget>>,
    pub provider: gtk::CssProvider,
    // One bounded stylesheet per plugin: repeated calls replace, not append.
    pub extra_css: RefCell<HashMap<String, String>>,
    pub actions: RefCell<HashMap<String, String>>,
    pub native: RefCell<crate::rust_plugins::Runtime>,
    pub pending_change: Cell<bool>,
}

impl Host {
    pub fn new(app: &gtk::Application, config: Config, config_path: PathBuf) -> Rc<Self> {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .default_width(config.window.width)
            .default_height(config.window.height)
            .title(&config.window.title)
            .build();
        window.set_widget_name("quicknotes-window");
        // Request light GTK chrome even on desktops using dark system styling.
        // User/plugin GTK CSS can still customize the appearance.
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(false);
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.set_child(Some(&content));
        let header = gtk::HeaderBar::new();
        header.set_widget_name("quicknotes-header");
        let header_slot = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        header.pack_start(&header_slot);

        let open_btn = gtk::Button::with_label("Open");
        open_btn.set_tooltip_text(Some("Open a file (Ctrl+O)"));
        let save_btn = gtk::Button::with_label("Save");
        save_btn.set_tooltip_text(Some("Save (Ctrl+S)"));
        header.pack_end(&save_btn);
        header.pack_end(&open_btn);
        window.set_titlebar(Some(&header));

        let work_area = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        work_area.set_vexpand(true);
        work_area.set_hexpand(true);
        content.append(&work_area);

        let left = gtk::Box::new(gtk::Orientation::Vertical, 6);
        left.set_widget_name("quicknotes-left");
        left.set_visible(false);
        work_area.append(&left);

        let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        buffer.set_enable_undo(true);
        buffer.set_max_undo_levels(config.performance.undo_levels.clamp(1, 200));
        let text_view = gtk::TextView::with_buffer(&buffer);
        text_view.set_widget_name("quicknotes-editor");
        text_view.set_hexpand(true);
        text_view.set_vexpand(true);
        text_view.set_monospace(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&text_view));
        work_area.append(&scroller);

        let right = gtk::Box::new(gtk::Orientation::Vertical, 6);
        right.set_widget_name("quicknotes-right");
        right.set_visible(false);
        work_area.append(&right);

        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bottom.set_widget_name("quicknotes-bottom");
        bottom.set_visible(false);
        content.append(&bottom);

        let statusbar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        statusbar.set_widget_name("quicknotes-statusbar");
        let status_label = gtk::Label::new(Some("Ready"));
        status_label.set_widget_name("quicknotes-status");
        status_label.set_xalign(0.0);
        status_label.set_hexpand(true);
        statusbar.append(&status_label);
        let status_slot = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        statusbar.append(&status_slot);
        content.append(&statusbar);

        let provider = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &gtk::prelude::WidgetExt::display(&window),
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        let host = Rc::new(Self {
            app: app.clone(), window, text_view, buffer,
            config: RefCell::new(config), document_path: RefCell::new(None), config_path,
            header, statusbar, status_label,
            slots: HashMap::from([
                ("header", header_slot), ("left", left), ("right", right),
                ("bottom", bottom), ("status", status_slot),
            ]),
            widgets: RefCell::new(HashMap::new()), provider,
            extra_css: RefCell::new(HashMap::new()), actions: RefCell::new(HashMap::new()),
            native: RefCell::new(crate::rust_plugins::Runtime::default()),
            pending_change: Cell::new(false),
        });
        host.apply_settings();
        host.update_title();
        host.install_builtins();

        let weak = Rc::downgrade(&host);
        open_btn.connect_clicked(move |_| {
            if let Some(host) = weak.upgrade() { host.execute("file.open"); }
        });
        let weak = Rc::downgrade(&host);
        save_btn.connect_clicked(move |_| {
            if let Some(host) = weak.upgrade() { host.execute("file.save"); }
        });
        let weak = Rc::downgrade(&host);
        host.buffer.connect_modified_changed(move |_| {
            if let Some(host) = weak.upgrade() { host.update_title(); }
        });
        let weak = Rc::downgrade(&host);
        host.buffer.connect_changed(move |_| {
            if let Some(host) = weak.upgrade() { host.schedule_change(); }
        });
        let weak = Rc::downgrade(&host);
        host.window.connect_close_request(move |_| {
            if let Some(host) = weak.upgrade() {
                if host.buffer.is_modified() {
                    host.confirm_discard("Close QuickNotes and discard unsaved changes?", |h| {
                        h.buffer.set_modified(false);
                        h.window.close();
                    });
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        host.window.present();
        host.text_view.grab_focus();
        host
    }

    pub fn set_status(&self, message: impl AsRef<str>) {
        self.status_label.set_text(message.as_ref());
    }

    pub fn update_title(&self) {
        let config = self.config.borrow();
        let filename = self.document_path.borrow().as_ref()
            .map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".into());
        let dirty = if self.buffer.is_modified() { " •" } else { "" };
        self.window.set_title(Some(&format!(
            "{}{} — {}", filename, dirty, config.window.title
        )));
    }

    pub fn apply_settings(&self) {
        let cfg = self.config.borrow();
        self.header.set_visible(cfg.ui.header);
        self.statusbar.set_visible(cfg.ui.statusbar);
        self.text_view.set_wrap_mode(if cfg.editor.wrap {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        let margin = cfg.editor.margin.max(0);
        self.text_view.set_left_margin(margin);
        self.text_view.set_right_margin(margin);
        self.text_view.set_top_margin(margin);
        self.text_view.set_bottom_margin(margin);
        // Tab stops use the actual width of N spaces in the configured font.
        let context = self.text_view.pango_context();
        let layout = gtk::pango::Layout::new(&context);
        let font = gtk::pango::FontDescription::from_string(&format!(
            "{} {}", cfg.editor.font_family, cfg.editor.font_size.max(6)
        ));
        layout.set_font_description(Some(&font));
        layout.set_text(&" ".repeat(cfg.editor.tab_width.clamp(1, 16) as usize));
        let (tab_width, _) = layout.pixel_size();
        let mut tabs = gtk::pango::TabArray::new(1, true);
        tabs.set_tab(0, gtk::pango::TabAlign::Left, tab_width.max(1));
        self.text_view.set_tabs(&tabs);
        let css = Self::stylesheet(&cfg, &self.extra_css.borrow());
        self.provider.load_from_data(&css);
    }

    fn stylesheet(config: &Config, plugins: &HashMap<String, String>) -> String {
        let t: &Theme = &config.theme;
        let mut ordered: Vec<_> = plugins.iter().collect();
        ordered.sort_by_key(|(name, _)| *name);
        let plugin_css = ordered.into_iter().map(|(_, css)| css.as_str())
            .collect::<Vec<_>>().join("\n");
        // Values are trusted, locally edited configuration and plugin input.
        format!(r#"
            window#quicknotes-window, scrolledwindow {{ background-color: {background}; }}
            headerbar#quicknotes-header, box#quicknotes-statusbar {{
                background-color: {bar}; color: {text};
            }}
            headerbar#quicknotes-header {{ padding: 5px 10px; }}
            headerbar#quicknotes-header label {{ color: {text}; }}
            headerbar#quicknotes-header button {{
                background: {background}; color: {text};
                border: 1px solid {bar}; box-shadow: none;
            }}
            headerbar#quicknotes-header button label {{ color: {text}; }}
            box#quicknotes-statusbar {{ padding: 5px 12px; }}
            label#quicknotes-status {{ color: {status}; }}
            textview#quicknotes-editor, textview#quicknotes-editor text {{
                background-color: {background}; color: {text}; caret-color: {caret};
                font-family: "{font}"; font-size: {size}pt;
            }}
            textview#quicknotes-editor text selection {{
                background-color: {selection}; color: {selection_text};
            }}
            button {{ border-radius: 7px; }}
            button:hover {{ border-color: {accent}; }}
            box#quicknotes-left, box#quicknotes-right, box#quicknotes-bottom {{
                background-color: {bar}; padding: 12px;
            }}
            .plugin-label {{ color: {status}; }}
            {custom}
            {extra}
        "#,
            background = t.background, bar = t.bar, text = t.text,
            caret = t.caret, selection = t.selection,
            selection_text = t.selection_text, status = t.status,
            accent = t.accent,
            font = config.editor.font_family.replace('"', ""),
            size = config.editor.font_size.max(6),
            custom = t.custom_css,
            extra = plugin_css,
        )
    }

    fn install_builtins(self: &Rc<Self>) {
        for (id, default_accel) in [
            ("file.new", "<Primary>n"), ("file.open", "<Primary>o"),
            ("file.save", "<Primary>s"),
            ("file.save_as", "<Primary><Shift>s"),
            ("edit.undo", "<Primary>z"),
            ("edit.redo", "<Primary><Shift>z"),
        ] {
            self.install_action(id, Some(default_accel));
        }
    }

    pub fn install_action(self: &Rc<Self>, id: &str, default_accel: Option<&str>) {
        if self.actions.borrow().contains_key(id) { return; }
        let action_name = format!("cmd-{}", id.replace('.', "-"));
        let action = gio::SimpleAction::new(&action_name, None);
        let weak = Rc::downgrade(self);
        let command = id.to_string();
        action.connect_activate(move |_, _| {
            if let Some(host) = weak.upgrade() { host.execute(&command); }
        });
        self.app.add_action(&action);
        let binding = self.config.borrow().keys.get(id).cloned()
            .or_else(|| default_accel.map(String::from));
        if let Some(binding) = binding {
            if !binding.trim().is_empty() {
                self.app.set_accels_for_action(&format!("app.{action_name}"), &[&binding]);
            }
        }
        self.actions.borrow_mut().insert(id.into(), action_name);
    }

    pub fn execute(self: &Rc<Self>, id: &str) {
        match id {
            "file.new" => self.confirm_discard("Discard changes and create a new file?", |h| {
                h.buffer.set_text("");
                h.buffer.set_modified(false);
                *h.document_path.borrow_mut() = None;
                h.update_title();
                h.emit("open");
                h.set_status("New document");
            }),
            "file.open" => self.confirm_discard("Discard changes and open another file?", |h| {
                h.show_file_dialog(false);
            }),
            "file.save" => {
                let path = self.document_path.borrow().clone();
                match path {
                    Some(path) => self.save_path(&path),
                    None => self.show_file_dialog(true),
                }
            }
            "file.save_as" => self.show_file_dialog(true),
            "edit.undo" => self.buffer.undo(),
            "edit.redo" => self.buffer.redo(),
            other => {
                let (callback, ptr) = {
                    let native = self.native.borrow();
                    (native.invoke(other), native.api_ptr())
                };
                if let Some(callback) = callback {
                    if !ptr.is_null() { callback.call(ptr); }
                } else {
                    self.set_status(format!("Unknown command: {other}"));
                }
            }
        }
    }

    pub fn emit(&self, event: &str) {
        let (callbacks, ptr) = {
            let runtime = self.native.borrow();
            (runtime.event_callbacks(event), runtime.api_ptr())
        };
        if !ptr.is_null() {
            for callback in callbacks { callback.call(ptr); }
        }
    }

    fn schedule_change(self: &Rc<Self>) {
        if !self.native.borrow().has_event("change") { return; }
        if self.pending_change.replace(true) { return; }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(100), move || {
            if let Some(host) = weak.upgrade() {
                host.pending_change.set(false);
                host.emit("change");
            }
        });
    }

    fn show_file_dialog(self: &Rc<Self>, saving: bool) {
        let dialog = gtk::FileChooserNative::new(
            Some(if saving { "Save document" } else { "Open document" }),
            Some(&self.window),
            if saving { gtk::FileChooserAction::Save } else { gtk::FileChooserAction::Open },
            Some(if saving { "Save" } else { "Open" }),
            Some("Cancel"),
        );
        if saving {
            if let Some(path) = self.document_path.borrow().as_ref() {
                let file = gio::File::for_path(path);
                let _ = dialog.set_file(&file);
            }
        }
        let weak = Rc::downgrade(self);
        dialog.connect_response(move |dialog, response| {
            if response == gtk::ResponseType::Accept {
                if let Some(path) = dialog.file().and_then(|file| file.path()) {
                    if let Some(host) = weak.upgrade() {
                        if saving { host.save_path(&path); }
                        else { host.open_path(&path); }
                    }
                }
            }
            dialog.destroy();
        });
        dialog.show();
    }

    fn confirm_discard(self: &Rc<Self>, question: &str, action: impl FnOnce(Rc<Self>) + 'static) {
        if !self.buffer.is_modified() {
            action(self.clone());
            return;
        }
        let dialog = gtk::MessageDialog::builder()
            .transient_for(&self.window)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .text("Unsaved changes")
            .secondary_text(question)
            .build();
        dialog.add_button("Cancel", gtk::ResponseType::Cancel);
        dialog.add_button("Discard", gtk::ResponseType::Accept);
        let weak = Rc::downgrade(self);
        let action = RefCell::new(Some(action));
        dialog.connect_response(move |dialog, response| {
            dialog.close();
            if response == gtk::ResponseType::Accept {
                if let Some(host) = weak.upgrade() {
                    if let Some(action) = action.borrow_mut().take() { action(host); }
                }
            }
        });
        dialog.present();
    }

    pub fn open_path(&self, path: &Path) {
        let max_bytes = self.config.borrow().performance.max_open_kib.max(1)
            .saturating_mul(1024);
        if let Ok(metadata) = fs::metadata(path) {
            if metadata.len() > max_bytes as u64 {
                self.set_status(format!(
                    "File exceeds the {} KiB low-memory open limit. Change [performance].max_open_kib in config.toml.",
                    max_bytes / 1024
                ));
                return;
            }
        }
        // QUICKNOTES_RICH_FORMAT_V1: Dispatch file formats to registered plugins.
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            let callback = { self.native.borrow().file_handler(extension) };
            if let Some(callback) = callback {
                let api = { self.native.borrow().api_ptr() };
                if callback.run(api, path, false) {
                    self.buffer.set_modified(false);
                    *self.document_path.borrow_mut() = Some(path.to_path_buf());
                    self.update_title();
                    self.set_status(format!("Opened {}", path.display()));
                    self.emit("open");
                    self.text_view.grab_focus();
                }
                return; // Failed plugin import must NOT replace the current document.
            }
        }
        match fs::read_to_string(path) {
            Ok(text) => {
                if text.len() > max_bytes {
                    self.set_status("File grew beyond low-memory open limit; not loaded");
                    return;
                }
                self.buffer.set_text(&text);
                self.buffer.set_modified(false);
                *self.document_path.borrow_mut() = Some(path.to_path_buf());
                self.update_title();
                self.set_status(format!("Opened {}", path.display()));
                self.emit("open");
                self.text_view.grab_focus();
            }
            Err(e) => self.set_status(format!("Open failed: {e}")),
        }
    }

    fn save_path(&self, path: &Path) {
        // QUICKNOTES_RICH_SAVE_V1: File types are handled by optional plugins.
        if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
            let callback = { self.native.borrow().file_handler(extension) };
            if let Some(callback) = callback {
                let api = { self.native.borrow().api_ptr() };
                if callback.run(api, path, true) {
                    *self.document_path.borrow_mut() = Some(path.to_path_buf());
                    self.buffer.set_modified(false);
                    self.update_title();
                    self.set_status(format!("Saved {}", path.display()));
                    self.emit("save");
                }
                return;
            }
            // Never accidentally write plain UTF-8 bytes to recognized office formats.
            if ["docx", "odt", "xlsx", "pptx", "pdf"].contains(&extension.to_ascii_lowercase().as_str()) {
                self.set_status(format!("No plugin enabled to save .{extension}; document not written"));
                return;
            }
        }
        let text = self.buffer.text(&self.buffer.start_iter(), &self.buffer.end_iter(), false);
        match fs::write(path, text.as_str()) {
            Ok(()) => {
                *self.document_path.borrow_mut() = Some(path.to_path_buf());
                self.buffer.set_modified(false);
                self.update_title();
                self.set_status(format!("Saved {}", path.display()));
                self.emit("save");
            }
            Err(e) => self.set_status(format!("Save failed: {e}")),
        }
    }

    pub fn add_label(&self, slot: &str, id: &str, text: &str) -> Result<(), String> {
        if let Some(existing) = self.widgets.borrow().get(id) {
            if let Some(label) = existing.downcast_ref::<gtk::Label>() {
                label.set_text(text);
                return Ok(());
            }
            return Err(format!("widget '{id}' already exists and is not a label"));
        }
        let parent = self.slots.get(slot).ok_or_else(|| format!("Unknown UI slot: '{slot}'"))?;
        let label = gtk::Label::new(Some(text));
        label.add_css_class("plugin-label");
        label.set_xalign(0.0);
        label.set_widget_name(id);
        parent.append(&label);
        parent.set_visible(true);
        self.widgets.borrow_mut().insert(id.into(), label.upcast());
        Ok(())
    }

    pub fn add_button(self: &Rc<Self>, slot: &str, id: &str, text: &str, command: &str) -> Result<(), String> {
        if self.widgets.borrow().contains_key(id) {
            return Err(format!("widget '{id}' already exists"));
        }
        let parent = self.slots.get(slot).ok_or_else(|| format!("Unknown UI slot: '{slot}'"))?;
        let button = gtk::Button::with_label(text);
        button.add_css_class("plugin-button");
        button.set_widget_name(id);
        let command = command.to_string();
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(host) = weak.upgrade() { host.execute(&command); }
        });
        parent.append(&button);
        parent.set_visible(true);
        self.widgets.borrow_mut().insert(id.into(), button.upcast());
        Ok(())
    }

    pub fn remove_widget(&self, id: &str) -> bool {
        let widget = self.widgets.borrow_mut().remove(id);
        if let Some(widget) = widget {
            if let Some(parent) = widget.parent().and_then(|w| w.downcast::<gtk::Box>().ok()) {
                parent.remove(&widget);
                if parent.first_child().is_none() {
                    let slot = parent.widget_name();
                    if slot == "quicknotes-left" || slot == "quicknotes-right" || slot == "quicknotes-bottom" {
                        parent.set_visible(false);
                    }
                }
            }
            true
        } else { false }
    }

    pub fn set_widget_text(&self, id: &str, text: &str) -> Result<(), String> {
        let widgets = self.widgets.borrow();
        let widget = widgets.get(id).ok_or_else(|| format!("No widget named '{id}'"))?;
        if let Some(label) = widget.downcast_ref::<gtk::Label>() { label.set_text(text); Ok(()) }
        else if let Some(button) = widget.downcast_ref::<gtk::Button>() { button.set_label(text); Ok(()) }
        else { Err(format!("Widget '{id}' does not support text")) }
    }

    pub fn set_slot_visible(&self, slot: &str, visible: bool) -> Result<(), String> {
        match slot {
            "header" => self.header.set_visible(visible),
            "statusbar" => self.statusbar.set_visible(visible),
            other => self.slots.get(other)
                .ok_or_else(|| format!("Unknown slot '{other}'"))?
                .set_visible(visible),
        }
        Ok(())
    }

    pub fn set_plugin_css(&self, plugin: &str, css: String) -> Result<(), String> {
        const MAX_PER_PLUGIN: usize = 32 * 1024;
        const MAX_TOTAL: usize = 64 * 1024;
        if css.len() > MAX_PER_PLUGIN {
            return Err("plugin CSS exceeds 32 KiB".into());
        }
        let mut styles = self.extra_css.borrow_mut();
        let old_len = styles.get(plugin).map_or(0, String::len);
        let new_total = styles.values().map(String::len).sum::<usize>()
            - old_len + css.len();
        if new_total > MAX_TOTAL {
            return Err("all plugin styles exceed 64 KiB".into());
        }
        styles.insert(plugin.to_owned(), css);
        drop(styles);
        self.apply_settings();
        Ok(())
    }
}
