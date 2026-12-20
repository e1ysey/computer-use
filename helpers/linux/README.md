# Computer Use helper for Linux (X11 + AT-SPI)

`computer-use-helper-linux` is the prebuilt Linux backend for Computer Use (the
`vendor-linux` backend). It speaks the newline-JSON helper protocol described
in `docs/PROTOCOL.md` §3 and provides:

- `list_windows`, `get_window_state` (AT-SPI accessibility tree + screenshot),
  `get_screenshot`, `list_apps`, `launch_app`, `activate_window`
- input: `click`, `move`, `move_relative`, `drag`, `scroll`, `press_key`,
  `key_down`, `key_up`, `type_text`, `type_characters`
- `clipboard_read` / `clipboard_write` / `clipboard_release` (snapshot handles)
- `perform_secondary_action`

The daemon spawns it as `computer-use-helper-linux server` automatically.

Override the binary path with `COMPUTER_USE_LINUX_BIN` or the config key
`vendorLinuxBin`.
