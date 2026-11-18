#!/usr/bin/env python3
"""Run bounded, matched-scale foreground Oxide/Core Animation opaque-tile trials."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import statistics
import subprocess

from PIL import Image, ImageChops, ImageCms, ImageDraw


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def median(rows, key):
    return statistics.median(row[key] for row in rows)


def png_pixels(path):
    with Image.open(path) as image:
        if image.info.get("icc_profile"):
            profile = ImageCms.ImageCmsProfile(io.BytesIO(image.info["icc_profile"]))
            rgba = ImageCms.profileToProfile(image, profile, ImageCms.createProfile("sRGB"), outputMode="RGBA")
        else:
            rgba = image.convert("RGBA")
        return (*rgba.size, rgba.tobytes())


def expected_image(scale, state):
    width, height = int(390 * scale), int(844 * scale)
    image = Image.new("RGBA", (width, height), (0, 0, 0, 255))
    draw = ImageDraw.Draw(image)
    values = [0] * 64
    for generation in range(1 if state != "changed" else 2):
        for index in range((generation % 8) * 8, (generation % 8) * 8 + 8):
            values[index] = (generation // 8 + index % 7 + 1) % 8
    for index in range(64):
        group, local = index // 16, index % 16
        x = (18 if group % 2 == 0 else 206) + (local % 4) * 39
        y = (28 if group < 2 else 438) + (local // 4) * 92
        value = values[index]
        color = (255 if value & 4 else 0, 255 if value & 2 else 0, 255 if value & 1 else 0, 255)
        draw.rectangle((x * scale, y * scale, (x + 48) * scale - 1, (y + 56) * scale - 1), fill=color)
    return image


def expected_check(path, scale, state):
    width, height, pixels = png_pixels(path)
    actual = Image.frombytes("RGBA", (width, height), pixels)
    expected = expected_image(scale, state)
    if actual.size != expected.size:
        return {"valid": False, "reason": "unexpected dimensions", "actual": list(actual.size), "expected": list(expected.size)}
    difference = ImageChops.difference(actual, expected)
    flipped = ImageChops.difference(actual, expected.transpose(Image.Transpose.FLIP_TOP_BOTTOM))
    delta = list(difference.getdata())
    wrong = sum(max(pixel) > 4 for pixel in delta)
    return {"valid": wrong == 0, "different_pixels_gt4": wrong, "max_channel_delta": max((max(pixel) for pixel in delta), default=0),
            "y_flip_detected": sum(max(pixel) > 4 for pixel in flipped.getdata()) < wrong,
            "decoded_sha256": hashlib.sha256(pixels).hexdigest()}


def compare_captures(rows):
    comparisons = []
    for trial in sorted({row["trial"] for row in rows}):
        pair = {row["mode"]: row["receipt"] for row in rows if row["trial"] == trial}
        states = {}
        for state in ("initial", "changed", "restored"):
            try:
                captures = {mode: {capture["state"]: capture for capture in receipt["captures"]} for mode, receipt in pair.items()}
                ca = png_pixels(Path(captures["ca"][state]["path"]))
                oxide = png_pixels(Path(captures["oxide"][state]["path"]))
                scale = pair["ca"]["backing_scale"]
                def content(image):
                    raw = image[2]
                    nonblack = sum(raw[index:index + 3] != b"\0\0\0" and raw[index + 3] == 255 for index in range(0, len(raw), 4))
                    return {"all_opaque": all(raw[index + 3] == 255 for index in range(0, len(raw), 4)),
                            "nonblack_pixels": nonblack, "expected_nonblack_at_least": 1,
                            "valid": nonblack > 0}
                states[state] = {"dimensions_match": ca[:2] == oxide[:2],
                                 "ca_content": content(ca), "oxide_content": content(oxide),
                                 "ca_expected": expected_check(Path(captures["ca"][state]["path"]), scale, state),
                                 "oxide_expected": expected_check(Path(captures["oxide"][state]["path"]), scale, state)}
            except (KeyError, OSError, ValueError) as error:
                states[state] = {"error": str(error)}
        comparisons.append({"trial": trial, "states": states,
                            "modes_complete": set(pair) == {"ca", "oxide"},
                            "matched_scale": len({(tuple(receipt["drawable_pixels"]), receipt["backing_scale"]) for receipt in pair.values()}) == 1,
                            "restored_matches_initial_per_renderer": {mode: pair[mode]["capture_sha256"].get("initial") == pair[mode]["capture_sha256"].get("restored") for mode in pair}})
    return comparisons


def run(binary, output, mode, trial, warmup, duration):
    directory = output / "runs" / ("%02d-%s" % (trial, mode))
    directory.mkdir(parents=True)
    receipt_path, capture_path = directory / "receipt.json", directory / "reference.png"
    env = os.environ.copy()
    env.update({"OXIDE_MAC_TILE_CONTROL": "1", "OXIDE_MAC_TILE_MODE": mode,
                "OXIDE_MAC_WARMUP": str(warmup), "OXIDE_MAC_DURATION": str(duration),
                "OXIDE_MAC_OUTPUT": str(receipt_path), "OXIDE_MAC_CAPTURE": str(capture_path)})
    with (directory / "runner.log").open("w") as log:
        try:
            completed = subprocess.run([str(binary)], env=env, stdout=log, stderr=subprocess.STDOUT, timeout=warmup + duration + 20)
        except subprocess.TimeoutExpired:
            return {"trial": trial, "mode": mode, "exit_code": 124, "valid": False,
                    "reason": "foreground run or post-measurement drain exceeded its time bound", "receipt": None}
    receipt = json.loads(receipt_path.read_text()) if receipt_path.exists() else None
    valid = completed.returncode == 0 and receipt is not None and receipt.get("visible_throughout_measurement")
    if receipt:
        captures = receipt.get("captures", [])
        target = receipt.get("mutation_target", 0)
        valid = valid and receipt.get("frame_driver") == "display-link" and target > 0
        valid = valid and receipt.get("submitted_mutations") == target
        valid = valid and (mode != "oxide" or receipt.get("actual_presented_mutations") == target)
        valid = valid and len(captures) == 3 and all(capture.get("available") for capture in captures)
        valid = valid and receipt.get("duration_seconds", 0) >= duration * .95
        receipt["capture_sha256"] = {capture["state"]: hashlib.sha256(png_pixels(Path(capture["path"]))[2]).hexdigest() for capture in captures if capture.get("available") and Path(capture["path"]).is_file()}
    return {"trial": trial, "mode": mode, "exit_code": completed.returncode, "valid": valid, "receipt": receipt}


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        "Verification: cargo build --release -p oxide-macos-comparison; "
        "python3 host/apple-comparison/tools/run_macos_opaque_tiles.py --binary target/release/oxide-macos-comparison "
        "--output /absolute/external/mac/opaque-tiles --repeats 5. "
        "summary.json records matched scale, decoded initial/changed/restored capture checks, and delivery scope."))
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--warmup", type=float, default=2.0)
    parser.add_argument("--duration", type=float, default=4.0)
    args = parser.parse_args()
    binary, output = args.binary.resolve(), args.output.resolve()
    if args.repeats < 1 or args.warmup <= 0 or args.duration <= 0:
        parser.error("repeats, warmup, and duration must be positive")
    if not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("binary must be executable")
    if output.exists() and any(output.iterdir()):
        parser.error("output must be new or empty")
    output.mkdir(parents=True, exist_ok=True)
    rows = []
    for trial in range(args.repeats):
        order = ("oxide", "ca") if trial % 2 else ("ca", "oxide")
        for mode in order:
            row = run(binary, output, mode, trial, args.warmup, args.duration)
            rows.append(row)
            (output / "progress.json").write_text(json.dumps({"runs": rows}, indent=2) + "\n")
            print(json.dumps({key: row[key] for key in ("trial", "mode", "exit_code", "valid")}), flush=True)
            if not row["receipt"] or row["exit_code"] != 0:
                (output / "rejected.json").write_text(json.dumps({"reason": "foreground delivery, visibility, capture, or duration gate failed", "run": row}, indent=2) + "\n")
                raise SystemExit(1)
    sides = {mode: [row["receipt"] for row in rows if row["mode"] == mode] for mode in ("oxide", "ca")}
    fidelity_pairs = compare_captures(rows)
    fidelity_valid = bool(fidelity_pairs) and all(
        pair.get("modes_complete") and pair.get("matched_scale") and all(state.get("dimensions_match") and state.get("ca_content", {}).get("valid") and state.get("oxide_content", {}).get("valid")
            and state.get("ca_expected", {}).get("valid") and state.get("oxide_expected", {}).get("valid")
            for state in pair.get("states", {}).values())
        and all(pair.get("restored_matches_initial_per_renderer", {}).values())
        and all(pair[mode]["capture_sha256"].get("initial") != pair[mode]["capture_sha256"].get("changed") for mode in pair if mode in ("ca", "oxide"))
        for pair in fidelity_pairs)
    summary = {
        "schema": 1,
        "scope": "bounded foreground macOS diagnostic only; not iPhone/UIKit evidence",
        "workload": "64 opaque tiles; eight deterministic palette updates per display tick; same 390-point geometry and current display backing scale",
        "binary_sha256": sha256(binary), "repeats": args.repeats, "warmup_seconds": args.warmup, "duration_seconds": args.duration,
        "matched_backing_scale": all(pair.get("matched_scale") for pair in fidelity_pairs),
        "matched_drawable_pixels": all(pair.get("matched_scale") for pair in fidelity_pairs),
        "capture_dimensions_match": all(state.get("dimensions_match") for pair in fidelity_pairs for state in pair.get("states", {}).values()),
        "accepted": fidelity_valid and all(row["valid"] for row in rows),
        "all_runs_delivery_valid": all(row["valid"] for row in rows),
        "fidelity": {"reference_frames": "initial, changed, and restored deterministic opaque-tile states after measurement; Oxide uses live CAMetalDrawable readback and CA uses its visible layer cache",
                     "expected_pixel_verdict": "equal" if fidelity_valid else "different pixels, wrong painter order, color conversion, or y orientation; inspect per-trial counts",
                     "pairs": fidelity_pairs,
                     "capture_sha256": {mode: [receipt["capture_sha256"] for receipt in receipts] for mode, receipts in sides.items()}},
        "delivery": {"oxide": "exact submitted mutations plus thread-safe CAMetalDrawable actual-presented count", "ca": "exact display-link submitted mutations; actual per-layer presentation is unavailable and is not inferred"},
        "metrics": {mode: {"cpu_us_p50": median(receipts, "cpu_us"),
                            "footprint_warm_bytes_p50": median(receipts, "footprint_warm"),
                            "footprint_end_bytes_p50": median(receipts, "footprint_end"),
                            "footprint_delta_bytes_p50": median(receipts, "footprint_delta_bytes"),
                            "display_callbacks_p50": median(receipts, "display_callbacks"),
                            "submitted_mutations_p50": median(receipts, "submitted_mutations")}
                    for mode, receipts in sides.items()},
        "runs": rows,
    }
    cpu_deltas = [pair["oxide"]["cpu_us"] - pair["ca"]["cpu_us"] for pair in ({row["mode"]: row["receipt"] for row in rows if row["trial"] == trial} for trial in range(args.repeats))]
    footprint_deltas = [pair["oxide"]["footprint_delta_bytes"] - pair["ca"]["footprint_delta_bytes"] for pair in ({row["mode"]: row["receipt"] for row in rows if row["trial"] == trial} for trial in range(args.repeats))]
    summary["paired_deltas"] = {"cpu_us_oxide_minus_ca": {"values": cpu_deltas, "range": [min(cpu_deltas), max(cpu_deltas)]},
                                "footprint_delta_bytes_oxide_minus_ca": {"values": footprint_deltas, "range": [min(footprint_deltas), max(footprint_deltas)]}}
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary["metrics"], indent=2))
    if not summary["accepted"]:
        raise SystemExit("rejected: one or more workload, delivery, visibility, or decoded fidelity gates failed; see summary.json")


if __name__ == "__main__":
    main()
