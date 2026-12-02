"""The Rust daemon's key table must match python-evdev, which the GUI writes with."""

import importlib.util
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GENERATOR = ROOT / "crates" / "linmbc_core" / "tools" / "gen_keys.py"
TABLE = ROOT / "crates" / "linmbc_core" / "src" / "keys_table.rs"


def test_generated_rust_key_table_is_current():
    spec = importlib.util.spec_from_file_location("gen_keys", GENERATOR)
    gen = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(gen)
    assert TABLE.read_text(encoding="utf-8") == gen.render(), (
        "stale: run .venv/bin/python crates/linmbc_core/tools/gen_keys.py"
    )
