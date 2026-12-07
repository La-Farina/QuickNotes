"""Check QuickNotes public defaults and presence of the opt-in plugin API."""
from pathlib import Path
import tomllib

root = Path(__file__).resolve().parents[1]
conf = tomllib.loads((root / "config.example.toml").read_text())
assert conf["window"]["title"] == "QuickNotes"
assert conf["theme"]["background"] == "#ffffff"
assert conf.get("plugins", {}) == {}, "Bundled plugins are not allowed"
assert conf["performance"]["gdk_disable"] == "gl,vulkan"
assert not (root / "plugins").exists(), "No bundled plugin directory"
assert not (root / "src/plugins.rs").exists(), "Legacy Lua engine must be removed"
assert (root / "src/rust_plugins.rs").is_file(), "Native plugin loader required"
assert (root / "src/plugin_abi.rs").is_file(), "Native plugin ABI required"
assert 'quicknotes_plugin_init' in (root / 'src/rust_plugins.rs').read_text()
assert 'mod rust_plugins;' in (root / 'src/main.rs').read_text()
assert 'mod plugins;' not in (root / 'src/main.rs').read_text()
assert (root/'Cargo.toml').read_text().find('name = "quicknotes"') >= 0
print('PASS: QuickNotes defaults and native plugin support (no bundled plugins)')
