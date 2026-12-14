"""Unit tests for Pi programmer e-paper airport-safe barcode label and SPARE threshold helpers."""
import importlib.util
import argparse
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

REPO_ROOT = Path(__file__).resolve().parent.parent


def _load_epd_module():
    path = REPO_ROOT / "bin" / "epd-status.py"
    spec = importlib.util.spec_from_file_location("epd_status_mod", path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["epd_status_mod"] = mod
    spec.loader.exec_module(mod)
    return mod


class _FakeEpd:
    """Minimal epd2in13_V2-shaped driver double recording init/display/sleep calls."""

    FULL_UPDATE = "full"

    def __init__(self):
        self.calls = []
        self.height, self.width = 250, 122

    def init(self, *args):
        self.calls.append("init")

    def display(self, *args):
        self.calls.append("display")

    def sleep(self):
        self.calls.append("sleep")

    def getbuffer(self, image):
        return image.tobytes()


class TestEpdAirportShutdown(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        try:
            import PIL  # noqa: F401
        except ImportError:
            raise unittest.SkipTest("Pillow (PIL) is not installed in this Python environment")
        cls.mod = _load_epd_module()

    def test_code39_encoding_structure(self):
        runs = self.mod.encode_code39("192717")
        # 8 characters (*192717*) * 9 elements + 7 inter-char gaps = 79 runs
        self.assertEqual(len(runs), 79)
        # Starts and ends with a bar
        self.assertTrue(runs[0][0])
        self.assertTrue(runs[-1][0])
        # Total units for 8 Code 39 chars: 8*(3*2 + 6*1) + 7 = 103 units
        self.assertEqual(sum(u for _, u in runs), 103)

    def test_airport_label_renders_250x122_and_212x104(self):
        img = self.mod.render_airport_label(250, 122, "USB Data Logger", "Type 5 v2", "192717")
        self.assertEqual(img.mode, "1")
        self.assertEqual(img.size, (250, 122))
        # Top inverted banner has black fill; barcode region has alternating bars & quiet zones
        self.assertEqual(img.getpixel((4, 4)), 0)
        self.assertEqual(img.getpixel((4, 80)), 255)  # left quiet zone
        barcode_row = [img.getpixel((x, 85)) for x in range(250)]
        self.assertIn(0, barcode_row)
        self.assertIn(255, barcode_row)

        small = self.mod.render_airport_label(212, 104, "USB Data Logger", "Type 5 v2", "192717")
        self.assertEqual(small.size, (212, 104))

    def test_spare_thresholds_read_from_policy(self):
        self.assertEqual(
            self.mod.ups_thresholds(
                {"shutdown_policy": {"warning_percent": 45.0, "low_battery_percent": 25.0}}
            ),
            (45.0, 25.0),
        )
        self.assertEqual(self.mod.ups_thresholds(None), (50.0, 30.0))

    def test_shutdown_style_defaults_to_warning_and_honors_spare_airport_flag(self):
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            mode_file = Path(tmp) / "spare-shutdown-mode"
            # Missing mode file -> default 'warning' (airport-safe is opt-in)
            self.assertEqual(self.mod.resolve_shutdown_style(None, str(mode_file)), "warning")
            # Normal mode file -> 'warning'
            mode_file.write_text("normal\n", encoding="ascii")
            self.assertEqual(self.mod.resolve_shutdown_style(None, str(mode_file)), "warning")
            # Airport mode written by spare-poweroff -> 'airport'
            mode_file.write_text("airport\n", encoding="ascii")
            self.assertEqual(self.mod.resolve_shutdown_style(None, str(mode_file)), "airport")
            # Explicit CLI flag overrides mode file
            self.assertEqual(self.mod.resolve_shutdown_style("warning", str(mode_file)), "warning")

    def test_bare_pi_writes_host_health_without_display_or_ups(self):
        args = argparse.Namespace(
            shutdown=False, shutdown_style=None, preview="", model="none",
            rotate=0, verbose=False, force=True,
        )
        with tempfile.TemporaryDirectory() as tmp, \
                patch.object(self.mod, "HOST_STATUS_PATH", str(Path(tmp) / "host-status.json")), \
                patch.object(self.mod, "fetch_spare", return_value=None), \
                patch.object(self.mod, "tool_version", return_value=None), \
                patch.object(self.mod, "load_epd", side_effect=AssertionError("must not touch HAT")):
            self.mod.run_refresh(args)
            status = json.loads((Path(tmp) / "host-status.json").read_text())
            self.assertIsNone(status["epd_model"])
            self.assertIn("hostname", status)
            self.assertIn("updated_at_unix", status)
            self.assertNotIn("token", status)

    def test_bare_pi_shutdown_never_touches_optional_display(self):
        args = argparse.Namespace(
            shutdown=True, shutdown_style="airport", preview="", model="none",
            rotate=0, verbose=False, force=True,
        )
        with patch.object(self.mod, "load_epd", side_effect=AssertionError("must not touch HAT")), \
                patch.object(self.mod, "fetch_spare", side_effect=AssertionError("no UPS needed")):
            self.mod.run_refresh(args)

    def test_shutdown_offline_fast_path_skips_network_and_completes_display(self):
        epd = _FakeEpd()
        args = argparse.Namespace(
            shutdown=True, shutdown_style="warning", preview="", model="epd2in13_V2",
            rotate=0, verbose=False, force=True,
        )
        with tempfile.TemporaryDirectory() as tmp, \
                patch.object(self.mod, "SPARE_SHUTDOWN_OFFLINE", True), \
                patch.object(self.mod, "load_epd", return_value=epd), \
                patch.object(self.mod, "fetch_spare", side_effect=AssertionError("network fetch during shutdown")), \
                patch.object(self.mod, "write_host_status", side_effect=AssertionError("host status during shutdown")), \
                patch.object(self.mod, "STATE", str(Path(tmp) / "epd-status.hash")):
            self.mod.run_refresh(args)
            # Shutdown screen must fully commit to the panel (init -> display -> sleep).
            self.assertEqual(epd.calls, ["init", "display", "sleep"])
            self.assertTrue((Path(tmp) / "epd-status.hash").exists())

    def test_shutdown_live_mode_fetches_when_offline_knob_disabled(self):
        epd = _FakeEpd()
        args = argparse.Namespace(
            shutdown=True, shutdown_style="warning", preview="", model="epd2in13_V2",
            rotate=0, verbose=False, force=True,
        )
        with tempfile.TemporaryDirectory() as tmp, \
                patch.object(self.mod, "SPARE_SHUTDOWN_OFFLINE", False), \
                patch.object(self.mod, "load_epd", return_value=epd), \
                patch.object(self.mod, "fetch_spare", return_value=None) as fetch, \
                patch.object(self.mod, "tool_version", return_value=None), \
                patch.object(self.mod, "STATE", str(Path(tmp) / "epd-status.hash")):
            self.mod.run_refresh(args)
        fetch.assert_called_once()
        self.assertEqual(epd.calls, ["init", "display", "sleep"])


if __name__ == "__main__":
    unittest.main()
