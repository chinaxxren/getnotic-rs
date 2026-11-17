"""Cross-platform interface catalog and presentation-boundary regressions.

No model, translation API, display server or third-party Python package needed.
Run from getnotic-rs: python3 -m unittest discover -s scripts/tests
"""

import importlib.util
import json
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "sync-localizations.py"
spec = importlib.util.spec_from_file_location("sync_localizations", SCRIPT)
sync = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sync)
ROOT = sync.ROOT
CRATES = ROOT / "getnotic-rs/crates"
APP = CRATES / "getnotic-app/src"
STRING = re.compile(r'"(?:[^"\\]|\\.)*"')


def first_argument(source, start):
    """Read a Rust argument, retaining nested conditions but not other args."""
    depth = 0
    index = start
    while index < len(source):
        ch = source[index]
        if ch == '"':
            match = STRING.match(source, index)
            if match:
                index = match.end()
                continue
        if depth == 0 and ch in ',)':
            return source[start:index]
        if ch in '([{':
            depth += 1
        elif ch in ')]}':
            depth -= 1
        index += 1
    return source[start:]


def strings(source):
    values = set()
    for match in STRING.finditer(source):
        literal = re.sub(r"\\u\{([0-9a-fA-F]+)\}", lambda m: chr(int(m[1], 16)), match[0])
        try:
            values.add(json.loads(literal))
        except json.JSONDecodeError:
            pass
    return values


def without_test_modules(source):
    """Remove cfg(test) modules while preserving later production code."""
    marker = re.compile(r"#\[cfg\(test\)\]\s*mod\s+\w+\s*\{")
    while match := marker.search(source):
        depth, index = 1, match.end()
        quoted = escaped = line_comment = block_comment = False
        while index < len(source) and depth:
            char = source[index]
            following = source[index + 1] if index + 1 < len(source) else ""
            if line_comment:
                line_comment = char != "\n"
            elif block_comment:
                if char == "*" and following == "/":
                    block_comment = False
                    index += 1
            elif quoted:
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == '"':
                    quoted = False
            elif char == '"':
                quoted = True
            elif char == "/" and following == "/":
                line_comment = True
                index += 1
            elif char == "/" and following == "*":
                block_comment = True
                index += 1
            elif char == "{":
                depth += 1
            elif char == "}":
                depth -= 1
            index += 1
        source = source[:match.start()] + source[index:]
    return source


def function_body(source, start):
    start = source.index('{', start)
    depth, index = 0, start
    while index < len(source):
        if source[index] == '"':
            match = STRING.match(source, index)
            if match:
                index = match.end()
                continue
        if source[index] == '{':
            depth += 1
        elif source[index] == '}':
            depth -= 1
            if depth == 0:
                return source[start:index + 1]
        index += 1
    raise ValueError('Unclosed Rust function')


def source_keys():
    """Literal lookup keys plus the explicitly supported dynamic providers.

    Model prompts, IDs, user content and serialized labels are not translated
    at their source; their presentation adapters are listed here instead.
    """
    keys = set()
    paths = list(APP.rglob("*.rs")) + [
        CRATES / "getnotic-platform/src/tray.rs",
        CRATES / "getnotic-i18n/src/lib.rs",
        # Errors from meeting import, merge and undo, shown as they are.
        CRATES / "getnotic-core/src/merge.rs",
        CRATES / "getnotic-engine/src/library_ops.rs",
    ]
    calls = re.compile(r'(?:getnotic_i18n::(?:tr|format)|crate::i18n::placeholder|\btr)\s*\(')
    for path in paths:
        if not path.exists():
            continue
        source = without_test_modules(path.read_text())
        for call in calls.finditer(source):
            keys.update(strings(first_argument(source, call.end())))
    # Static settings descriptors and names are looked up as they render.
    catalog = (APP / "pages/settings/catalog.rs").read_text()
    keys.update(json.loads(m[1]) for m in re.finditer(r'title:\s*("(?:[^"\\]|\\.)*")', catalog))
    for file, constant in [
        ("pages/people.rs", "PROVENANCE"),
        ("windows/screen_image.rs", "MISSING"),
        ("windows/screen_image.rs", "OTHER_KEY"),
    ]:
        if not (APP / file).exists():
            continue
        source = (APP / file).read_text()
        match = re.search(r'const ' + constant + r'[^=]*=\s*("(?:[^"\\]|\\.)*")', source)
        if match:
            keys.add(json.loads(match[1]))
    source = (APP / "pages/settings/meetings.rs").read_text().split("pub fn summary_language_label")[0]
    keys.update(json.loads(m[1]) for m in re.finditer(r'\("[^"\n]+",\s*("[^"\n]+")\)', source))
    source = (APP / "component_i18n.rs").read_text().split("struct ComponentTranslations")[0]
    keys.update(json.loads(m[1]) for m in re.finditer(r'\("[^"\n]+",\s*("[^"\n]+")\)', source))
    providers = [
        ("getnotic-core/src/settings.rs", {"label"}),
        ("getnotic-core/src/model/activity.rs", {"label"}),
        ("getnotic-core/src/model/outcomes.rs", {"label"}),
        ("getnotic-audio/src/recorder.rs", {"label"}),
        ("getnotic-agent/src/policy.rs", {"title", "detail", "confirmation_title", "confirmation_message", "confirmation_action"}),
        ("getnotic-agent/src/session.rs", {"reasoning_name"}),
        ("getnotic-i18n/src/lib.rs", {"count"}),
    ]
    for file, names in providers:
        if not (CRATES / file).exists():
            continue
        source = without_test_modules((CRATES / file).read_text())
        for function in re.finditer(r'\bfn (\w+)\([^\n]*', source):
            if function[1] not in names:
                continue
            block = function_body(source, function.start())
            keys.update(s for s in strings(block) if s[:1].isupper() or s.startswith('{count}'))
    policy_path = CRATES / "getnotic-agent/src/policy.rs"
    if policy_path.exists():
        policy = policy_path.read_text()
        match = re.search(r'PRIVATE_WORKSPACE_NOTICE[^=]*=\s*("[^"\n]+")', policy)
        if match:
            keys.add(json.loads(match[1]))
    for file in ["pages/live_transcription.rs", "pages/meetings/manual_summary.rs"]:
        language_options = (APP / file).read_text().split("fn language_label")[0]
        keys.update(json.loads(m[1]) for m in re.finditer(r'\("[a-z]{2}",\s*("(?:[^"\\]|\\.)*")\)', language_options))
    return keys


def settings_source_keys():
    keys = set()
    paths = list((APP / 'pages/settings').rglob('*.rs'))
    calls = re.compile(r'(?:getnotic_i18n::(?:tr|format)|crate::i18n::placeholder)\s*\(')
    for path in paths:
        source = without_test_modules(path.read_text())
        for call in calls.finditer(source):
            keys.update(strings(first_argument(source, call.end())))
    catalog = without_test_modules((APP / 'pages/settings/catalog.rs').read_text())
    keys.update(json.loads(value) for value in re.findall(r'title:\s*("(?:[^"\\]|\\.)*")', catalog))
    category = catalog.split('fn category_key', 1)[1]
    keys.update(json.loads(value) for value in re.findall(r'=>\s*("(?:[^"\\]|\\.)*")', category))
    return keys


class LocalizationTests(unittest.TestCase):
    def test_floating_window_copy_is_translated_in_chinese(self):
        chinese = json.loads((ROOT / 'getnotic-rs/localizations/zh-Hans.json').read_text())
        for name in ('hud.rs', 'pages/live_transcription.rs'):
            source = without_test_modules((APP / name).read_text())
            for call in re.finditer(r'getnotic_i18n::tr\s*\(', source):
                for key in strings(first_argument(source, call.end())):
                    with self.subTest(file=name, key=key):
                        self.assertTrue(key in chinese, f"Missing Chinese translation: {key}")
                        self.assertNotEqual(chinese[key], key)

    @classmethod
    def setUpClass(cls):
        cls.shared = json.loads((ROOT / "getnotic-rs/localizations/en.json").read_text())
        cls.codes = sorted(path.stem for path in (ROOT / "getnotic-rs/localizations").glob("*.json"))
        cls.desktop = {code: {} for code in cls.codes}

    def test_all_mac_languages_have_complete_desktop_catalogs(self):
        self.assertEqual(len(self.codes), 2)
        self.assertEqual(set(self.desktop), set(self.codes))

    def test_generated_catalogs_are_current(self):
        self.assertEqual(sync.OUTPUT.read_text(), sync.generate(), "Run scripts/sync-localizations.py")

    def test_app_lookup_keys_are_translated(self):
        for locale in self.codes:
            catalog = json.loads((ROOT / f"getnotic-rs/localizations/{locale}.json").read_text())
            self.assertFalse(source_keys() - catalog.keys(), f"{locale}: missing {sorted(source_keys() - catalog.keys())}")

    def test_application_ui_has_no_embedded_chinese_copy(self):
        embedded = set()
        for path in APP.rglob("*.rs"):
            source = without_test_modules(path.read_text())
            for line in source.splitlines():
                if line.lstrip().startswith("//"):
                    continue
                for value in strings(line):
                    if re.search(r"[\u3400-\u9fff]", value) and value != "说话人":
                        embedded.add(f"{path.relative_to(APP)}: {value}")
        self.assertFalse(embedded, "; ".join(sorted(embedded)))

    def test_theme_settings_are_translated_in_simplified_chinese(self):
        catalog = json.loads((ROOT / "getnotic-rs/localizations/zh-Hans.json").read_text())
        self.assertEqual(catalog["Theme"], "主题")
        self.assertEqual(catalog["Light"], "浅色")
        self.assertEqual(catalog["Dark"], "深色")
        self.assertEqual(catalog["Match System"], "跟随系统")

    def test_settings_lookup_keys_exist_in_simplified_chinese(self):
        catalog = json.loads((ROOT / "getnotic-rs/localizations/zh-Hans.json").read_text())
        self.assertFalse(settings_source_keys() - catalog.keys())

    def test_keyboard_hints_cannot_translate_key_names_as_ordinary_words(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            catalogs = root / 'getnotic-rs/localizations'
            catalogs.mkdir(parents=True)
            key = '{base} · Return asks · Ctrl+Return opens'
            (catalogs / 'en.json').write_text(json.dumps({key: key}))
            localized = catalogs / 'zh-Hans.json'
            localized.write_text(json.dumps({key: '{base} · Return提问 · Ctrl+Return打开'}))
            with patch.object(sync, 'ROOT', root):
                sync.read_desktop_catalogs(['en', 'zh-Hans'])
                localized.write_text(json.dumps({key: '{base} · 返回提问 · Ctrl+Return打开'}))
                with self.assertRaisesRegex(ValueError, 'changed keyboard names'):
                    sync.read_desktop_catalogs(['en', 'zh-Hans'])

    def test_invisible_characters_never_reach_the_rust_catalog(self):
        # Clippy denies a literal zero-width space, soft hyphen or word joiner.
        self.assertEqual(sync.rust_string('a\u200bb\u00adc\u2060d'), '"a\\u{200b}b\\u{ad}c\\u{2060}d"')
        self.assertIsNone(sync.INVISIBLE.search(sync.OUTPUT.read_text()))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            catalogs = root / 'getnotic-rs/localizations'
            catalogs.mkdir(parents=True)
            key = 'New lines appear as people speak.'
            (catalogs / 'en.json').write_text(json.dumps({key: key}))
            (catalogs / 'ur.json').write_text(json.dumps({key: 'نئی \u200b\u200bلکیریں'}))
            with patch.object(sync, 'ROOT', root):
                with self.assertRaisesRegex(ValueError, 'invisible character'):
                    sync.read_desktop_catalogs(['en', 'ur'])

    def test_identifiers_are_not_localized(self):
        for path in APP.rglob('*.rs'):
            source = path.read_text().split('#[cfg(test)]')[0]
            for call in re.finditer(r'(?:\.id|Button::new|InputState::new|\.key_context)\(', source):
                self.assertNotIn('getnotic_i18n::', first_argument(source, call.end()), str(path))

    def test_prompt_and_storage_grammars_remain_literal(self):
        source = (CRATES / 'getnotic-core/src/time.rs').read_text()
        self.assertIn('to_rfc3339_opts(SecondsFormat::Secs, true)', source)
        self.assertNotIn('getnotic_i18n::', source.split('pub fn clock_time')[0])
        for catalog in self.desktop.values():
            self.assertNotIn('{sender}: {text}', catalog)
            self.assertNotIn('%Y-%m-%d', catalog)


if __name__ == '__main__':
    unittest.main()
