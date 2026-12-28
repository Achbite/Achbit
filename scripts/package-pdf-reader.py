"""Compatibility entry point for the original PDF Reader publisher."""
import runpy
from pathlib import Path

if __name__ == '__main__':
    runpy.run_path(str(Path(__file__).with_name('package-native.py')))['main'](default_plugin='pdf')
