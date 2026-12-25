#!/usr/bin/env python3
"""Publish one GUI bundle through the real updater, preserving native files and user data."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "update-ui.py"
sys.path.insert(0, str(SCRIPT.parent))
spec = importlib.util.spec_from_file_location("ui_update", SCRIPT)
updater = importlib.util.module_from_spec(spec)
spec.loader.exec_module(updater)


def write(root, name, content):
    target = root / name
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(content)


def files(root):
    return {str(path.relative_to(root)): path.read_bytes() for path in root.rglob("*") if path.is_file()}


class UiUpdateTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(prefix="achbit-ui-publish-")
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        identity = patch.object(updater, 'signing_identity', return_value='A' * 40)
        same_identity = patch.object(updater, 'require_same_identity')
        self.identity = identity.start()
        self.same_identity = same_identity.start()
        self.addCleanup(identity.stop)
        self.addCleanup(same_identity.stop)
        self.assets, self.package = self.root / "assets", self.root / "package"
        self.target = self.package / "web-achbit-gui"
        write(self.assets, "index.html", b'<script type="module" src="assets/current.js"></script>')
        write(self.assets, "assets/current.js", b"new frontend")
        write(self.assets, "pdfjs/wasm/decoder.wasm", b"local renderer asset")
        write(self.target, "index.html", b"previous frontend")
        write(self.target, "assets/obsolete.js", b"old chunk")
        for name in ["achbit-kernel", "session-core/dist/sessionServiceBridge.js", "config/user-settings.json", "data/agent-runtime/session.sqlite3"]:
            write(self.package, name, f"keep original {name}".encode())

    def test_command_replaces_complete_gui_and_retains_other_files(self):
        before = files(self.package)
        subprocess.run([sys.executable, str(SCRIPT), "--assets", str(self.assets), "--package", str(self.package)], check=True)
        self.assertEqual(files(self.target), files(self.assets))
        for name, content in before.items():
            if not name.startswith("web-achbit-gui/"):
                self.assertEqual((self.package / name).read_bytes(), content)
        self.assertFalse((self.target / "assets/obsolete.js").exists())

    def test_incomplete_source_leaves_package_untouched(self):
        before = files(self.package)
        (self.assets / "index.html").unlink()
        with self.assertRaisesRegex(ValueError, "index.html"):
            updater.replace_ui(self.assets, self.target)
        self.assertEqual(files(self.package), before)

    def test_default_assets_follow_the_build_output_unless_overridden(self):
        for output in ("", "out path", str(self.root / "absolute")):
            with self.subTest(output=output), patch.dict(os.environ, ACHBIT_OUTPUT_DIR=output), \
                    patch.object(updater, "__file__", str(self.root / "scripts/update-ui.py")):
                expected = self.root / (output or "bin") / "ui/web-achbit-gui"
                write(expected, "index.html", f"from {output}".encode())
                for override in ([], ["--assets", str(self.assets)]):
                    with patch.object(sys, "argv", [str(SCRIPT), "--package", str(self.package), *override]):
                        self.assertEqual(updater.main(), 0)
                    self.assertEqual(files(self.target), files(self.assets if override else expected))

    def test_package_preserves_debug_hook_until_a_new_complete_one_arrives(self):
        hook = b'<script src="./debug/ui.js"></script>\n'
        app = self.root / "macos-arm64/Achbit-Debug.app"
        paths = [(self.package, self.target), (app.parent, app / "Contents/Resources/web-achbit-gui")]
        for package, target in paths:
            with self.subTest(package=package), patch.object(updater, "sign_app") as sign, \
                    patch.object(sys, "argv", [str(SCRIPT), "--package", str(package), "--assets", str(self.assets)]):
                write(target, "index.html", b"<head>" + hook + b"</head>old")
                write(target, "debug/ui.js", b"old script")
                write(target, "debug/chunks/helper.js", b"old helper")
                write(self.assets, "index.html", b"<head></head>new")
                before = files(self.assets)
                self.assertEqual(updater.main(), 0)
                self.assertEqual(sign.called, package == app.parent)
                self.assertEqual(files(self.assets), before)
                self.assertEqual((target / "index.html").read_bytes(), b"<head>" + hook + b"</head>new")
                self.assertEqual(files(target / "debug"), {"ui.js": b"old script", "chunks/helper.js": b"old helper"})
                current = files(target)
                write(self.assets, "index.html", b"<head>" + hook + b"</head>next")
                self.assertEqual(updater.main(), 1)
                self.assertEqual(files(target), current)
                write(self.assets, "debug/ui.js", b"new script")
                self.assertEqual(updater.main(), 0)
                self.assertEqual(files(target), files(self.assets))
                (self.assets / "debug/ui.js").unlink()
                (self.assets / "debug").rmdir()

    def test_stale_debug_folder_does_not_enable_diagnostics_in_normal_package(self):
        write(self.target, "debug/ui.js", b"unreferenced")
        write(self.assets, "index.html", b"<head></head>new")
        updater.replace_ui(self.assets, self.target, preserve_diagnostics=True)
        self.assertEqual(files(self.target), files(self.assets))

    def test_normal_package_rejects_debug_assets_without_touching_live_files(self):
        before = files(self.package)
        write(self.assets, 'index.html', b'<head><script src="./debug/ui.js"></script></head>')
        write(self.assets, 'debug/ui.js', b'diagnostics')
        with self.assertRaisesRegex(ValueError, 'Debug installation'):
            updater.replace_ui(self.assets, self.target, preserve_diagnostics=True)
        self.assertEqual(files(self.package), before)

    def test_plain_ui_output_does_not_inherit_debug_resources(self):
        write(self.target, "index.html", b'<head><script src="./debug/ui.js"></script></head>')
        write(self.target, "debug/ui.js", b"old debug build")
        with patch.object(sys, "argv", [str(SCRIPT), "--output", str(self.target), "--assets", str(self.assets)]):
            self.assertEqual(updater.main(), 0)
        self.assertEqual(files(self.target), files(self.assets))

    def test_signing_failure_restores_app_resources(self):
        app = self.package / "Achbit.app"
        target = app / "Contents/Resources/web-achbit-gui"
        write(target, "index.html", b"previous app resources")
        write(app, "Contents/_CodeSignature/CodeResources", b"original resource seal")
        write(app, "Contents/MacOS/Achbit", b"original signed executable")
        before = files(app)
        def fail_after_writing(staged_app, identity):
            write(staged_app, "Contents/_CodeSignature/CodeResources", b"partial new seal")
            write(staged_app, "Contents/MacOS/Achbit", b"partial new executable signature")
            raise OSError("signing failed")
        with patch.object(updater, "sign_app", side_effect=fail_after_writing):
            with self.assertRaisesRegex(OSError, "signing failed"):
                updater.replace_ui(self.assets, target, app)
        self.assertEqual(files(app), before)
        self.assertFalse(any(self.package.glob(".ui-update-*")))

    def test_signing_preflight_failure_does_not_modify_the_app(self):
        app = self.package / 'Achbit.app'
        target = app / 'Contents/Resources/web-achbit-gui'
        write(target, 'index.html', b'previous app resources')
        before = files(app)
        for check in (self.identity, self.same_identity):
            with self.subTest(check=check):
                check.side_effect = ValueError('signing identity unavailable or changed')
                with self.assertRaisesRegex(ValueError, 'signing identity'):
                    updater.replace_ui(self.assets, target, app)
                self.assertEqual(files(app), before)
                self.assertFalse(any(self.package.glob('.ui-update-*')))
                check.side_effect = None

    def test_app_and_standalone_command_destinations(self):
        app = self.package / "Achbit.app"
        target = app / "Contents/Resources/web-achbit-gui"
        write(target, "index.html", b"previous app resources")
        for argument, destination in [("--package", app), ("--output", self.root / "standalone")]:
            with patch.object(sys, "argv", [str(SCRIPT), "--assets", str(self.assets), argument, str(destination)]), patch.object(updater, "sign_app"):
                self.assertEqual(updater.main(), 0)
            published = target if argument == "--package" else destination
            self.assertEqual(files(published), files(self.assets))


if __name__ == "__main__":
    unittest.main()
