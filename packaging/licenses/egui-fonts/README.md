# Fonts inside the `linmbc` binary

egui compiles its default fonts into the program (crate `epaint_default_fonts`
0.37.0, licence `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`). These are
the licence texts that crate ships in `fonts/`, copied unchanged:

| File | Covers |
|---|---|
| `OFL.txt` | Noto Emoji (SIL Open Font License 1.1) |
| `UFL.txt` | Ubuntu Light (Ubuntu Font Licence 1.0) |
| `Hack-Regular.txt` | Hack (MIT; DejaVu/Bitstream Vera parts) |
| `emoji-icon-font-mit-license.txt`, `egui-icons.txt` | emoji-icon-font and egui's subset of it (MIT) |

Copy them again when eframe/egui is upgraded.
