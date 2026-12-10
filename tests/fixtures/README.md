# Test fixtures

- `query_printing.json`, `metadata.json`: real responses captured from a Klipper printer
  (Ender-3 V2, Moonraker v0.11), trimmed.
- `query_paused_runout.json`, `query_shutdown.json`: hand-written from the Klipper
  [Status Reference](https://www.klipper3d.org/Status_Reference.html) to cover states that are
  hard to capture on demand (filament runout pause, MCU shutdown).
