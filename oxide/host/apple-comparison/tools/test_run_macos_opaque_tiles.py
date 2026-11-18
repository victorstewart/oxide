#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("run_macos_opaque_tiles.py")
SPEC = importlib.util.spec_from_file_location("opaque_tiles", SCRIPT)
opaque_tiles = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(opaque_tiles)


class OpaqueTilesTests(unittest.TestCase):
   def test_expected_palette_and_painter_order_pass(self):
      with tempfile.TemporaryDirectory() as directory:
         path = Path(directory) / "initial.png"
         opaque_tiles.expected_image(2, "initial").save(path)
         self.assertTrue(opaque_tiles.expected_check(path, 2, "initial")["valid"])

   def test_y_flipped_capture_fails(self):
      with tempfile.TemporaryDirectory() as directory:
         path = Path(directory) / "flipped.png"
         opaque_tiles.expected_image(2, "changed").transpose(opaque_tiles.Image.Transpose.FLIP_TOP_BOTTOM).save(path)
         result = opaque_tiles.expected_check(path, 2, "changed")
         self.assertFalse(result["valid"])
         self.assertTrue(result["y_flip_detected"])

   def test_same_dimensions_different_scale_is_not_matched(self):
      rows = [
         {"trial": 0, "mode": "ca", "receipt": {"drawable_pixels": [780, 1688], "backing_scale": 2, "captures": [], "capture_sha256": {}}},
         {"trial": 0, "mode": "oxide", "receipt": {"drawable_pixels": [780, 1688], "backing_scale": 1, "captures": [], "capture_sha256": {}}},
      ]
      pair = opaque_tiles.compare_captures(rows)[0]
      self.assertFalse(pair["matched_scale"])


if __name__ == "__main__":
   unittest.main()
