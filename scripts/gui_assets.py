"""Assemble a complete GUI in a new directory before signing or publishing it."""
import shutil


DIAGNOSTIC_HOOK = '<script src="./debug/ui.js"></script>'


def copy_gui_assets(source, destination, diagnostics=None):
    shutil.copytree(source, destination)
    if diagnostics is None:
        return
    entry = destination / 'index.html'
    html = entry.read_text(encoding='utf-8')
    hook = DIAGNOSTIC_HOOK
    if hook in html:
        if html.count(hook) != 1 or not (destination / 'debug/ui.js').is_file():
            raise ValueError('Expected a single GUI diagnostic entry with debug/ui.js')
        return
    if html.count('</head>') != 1:
        raise ValueError('GUI entry must have one head for diagnostic assembly')
    if not (diagnostics / 'ui.js').is_file():
        raise ValueError(f'GUI diagnostic entry is missing: {diagnostics / "ui.js"}')
    shutil.copytree(diagnostics, destination / 'debug')
    entry.write_text(html.replace('</head>', hook + '\n</head>'), encoding='utf-8')
