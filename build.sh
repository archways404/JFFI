#!/bin/sh
set -eu
cd "$(dirname "$0")"
if ! command -v python3 >/dev/null 2>&1; then
    echo "Install Python 3.11.4 or newer. See docs/development.md." >&2
    exit 1
fi
exec python3 jffi.py build
