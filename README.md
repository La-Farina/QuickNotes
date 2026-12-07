# QuickNotes

A minimal **Rust + GTK4** text editor for Linux. It starts as a simple white
editor and becomes more capable through **optional native Rust plugins**.
No plugins are bundled, enabled, or compiled into the default app.

## Features

- White GTK4 interface, open/save/save as, UTF-8 text, undo/redo and shortcuts
- Single TOML config file at `~/.config/quicknotes/config.toml`
- Generic native Rust plugin loader, commands, shortcuts, UI slots, GTK CSS,
  events, timers, styled-text and file-format extension hooks
- Low-memory Cairo renderer; GL and Vulkan are disabled by default for the
  tested Gentoo ARM64 configuration (configurable if required)
- No WordStyle, ShowStats, Lua plugins or demo plugins are shipped

## Build on Gentoo

```sh
sudo emerge --ask dev-lang/rust-bin gui-libs/gtk:4 media-libs/graphene dev-util/pkgconf
cargo build --release
./target/release/quicknotes
```

The runtime requires GTK4 and its dependencies. Use a graphical Wayland or X11
session. To launch a file, run `./target/release/quicknotes note.txt`.

## Configuration

On first launch, QuickNotes creates the default config at
`~/.config/quicknotes/config.toml`, unless it already exists.
`--config PATH` selects a different unified config.

Plugins are **not** included in this repository. A user enables a trusted plugin
by adding `[plugins.SomeName]`, `enabled = true` and a multiline `code` string
containing Rust code in their config. The Rust source defines:

```text
pub fn init(ed: &quicknotes::Editor)
```

On startup, QuickNotes invokes `rustc` to compile enabled plugin code to a
cached native shared library under `~/.cache/quicknotes/rust-plugins`, then
loads it using the built-in ABI. Disabled or absent plugins are not compiled
or loaded. The API supports commands, shortcuts, UI widgets and layout slots,
CSS, timers, document events, styled text and optional file handlers.

**Security:** plugin code runs natively with your user permissions. It is not
sandboxed. Only enable code you trust. Plugins can increase memory usage.

## Performance

On one Gentoo ARM64 setup, the unextended editor previously
measured about **28 MB idle RSS** with Cairo and `gdk_disable = "gl,vulkan"`.
That is a measurement, not a 50 MB hard cap, and depends on GTK4, fonts,
loaded libraries, files and plugins. To measure on Linux:

```sh
./scripts/measure-memory.sh
```

## Limits

This is a lightweight text editor, **not a Word-compatible editor**.
DOCX import/export and rich text authoring require optional plugins that users
supply themselves. Text-file opens are limited to 1 MiB by default, configurable
via `performance.max_open_kib`. The plugin ABI is versioned but not yet
considered stable across future major releases. The generic API is extensive
but does not expose every possible GTK operation.

## Tests

```sh
python3 tests/check_assets.py
cargo test
```

## License

GNU General Public License version 3 or later (GPL-3.0-or-later; see `LICENSE`).
