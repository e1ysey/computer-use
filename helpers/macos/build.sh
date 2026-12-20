#!/usr/bin/env bash
# Build the Computer Use macOS helper (run on macOS with Xcode command line tools).
set -euo pipefail
cd "$(dirname "$0")"
swift build -c release
BIN=".build/release/computer-use-helper-macos"
mkdir -p bin
cp "$BIN" bin/computer-use-helper-macos
echo "built: $(pwd)/bin/computer-use-helper-macos"
echo
echo "Next:"
echo "  1. export COMPUTER_USE_HELPER_CMD=\"$(pwd)/bin/computer-use-helper-macos\""
echo "  2. export COMPUTER_USE_BACKEND=helper"
echo "  3. Grant Accessibility + Screen Recording to your terminal (or the helper) in"
echo "     System Settings -> Privacy & Security."
echo "  4. ./bin/computer-use-helper-macos permissions   (quick permission check)"
