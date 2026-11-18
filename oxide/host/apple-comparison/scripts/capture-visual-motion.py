#!/usr/bin/env python3
"""Sample live simulator visual transitions at known offsets from the measured run."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import time

from PIL import Image, ImageChops, ImageDraw


def sim(*args):
    return subprocess.check_output(['xcrun', 'simctl', *map(str, args)], text=True, timeout=60).strip()


def receipt(path, run_id, timeout, done=None):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.exists():
            result = json.loads(path.read_text())
            if result.get('run_id') == run_id and (done is None or result.get('status') in (done, 'failed')):
                if result.get('error'):
                    raise RuntimeError(result['error'])
                return result
        time.sleep(.08)
    raise RuntimeError(f'{path.name} did not reach the requested state for {run_id}')


def collect(args, side, name):
    bundle = f'com.oxide.comparison.{side}benchios'
    product = args.products / (name + '.app')
    sim('install', args.device, product)
    documents = Path(sim('get_app_container', args.device, bundle, 'data')) / 'Documents'
    run_id = f'motion-{side}-{time.time_ns()}'
    sim('launch', '--terminate-running-process', args.device, bundle, '-oxide-core-case', args.case,
        '-oxide-core-mode', 'legacy', '-oxide-core-run-id', run_id, '-oxide-core-motion-review')
    marker = receipt(documents / 'core-motion.json', run_id, 15)
    start = marker['core_run_wall_seconds']
    frames = []
    sheet = Image.new('RGB', (5 * 260, 2 * 596), 'white')
    labels = ImageDraw.Draw(sheet)
    for row, boundary in enumerate((2, 4)):
        previous = None
        for col, offset in enumerate((-.30, -.05, .20, .45, .65)):
            time.sleep(max(0, start + boundary + offset - time.time()))
            path = args.output / f'{side}-{boundary}-{col}.png'
            before = time.time() - start
            sim('io', args.device, 'screenshot', path)
            after = time.time() - start
            with Image.open(path) as raw:
                if raw.width < 1170 or raw.height < 2532:
                    raise ValueError('requires a simulator with the 390 × 844 point fixture at 3×')
                x, y = (raw.width - 1170) // 2, (raw.height - 2532) // 2
                crop = raw.convert('RGB').crop((x, y, x + 1170, y + 2532))
            crop.save(path)
            change = None
            if previous is not None:
                delta = ImageChops.difference(crop, previous)
                changed = delta.convert('L').point(lambda value: 255 if value else 0)
                change = {'bbox': delta.getbbox(), 'changed_luma_pixels': changed.histogram()[255]}
            frames.append({'boundary_seconds': boundary, 'target_offset_seconds': offset, 'capture_start_seconds': before,
                           'capture_end_seconds': after, 'path': path.name, 'previous_frame_difference': change,
                           'decoded_sha256': hashlib.sha256(crop.tobytes()).hexdigest()})
            sheet.paste(crop.resize((260, 563)), (260 * col, 596 * row + 28))
            labels.text((260 * col + 3, 596 * row + 4), f'{side}   {before:.2f} – {after:.2f} s', fill='black')
            previous = crop
    sheet_path = args.output / f'{side}-filmstrip.png'
    sheet.save(sheet_path)
    return {'run_id': run_id, 'executable_sha256': hashlib.sha256((product / name).read_bytes()).hexdigest(),
            'receipt': receipt(documents / 'core-result.json', run_id, 32, 'diagnostic-complete'),
            'motion': marker, 'frames': frames, 'filmstrip': sheet_path.name}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--device', required=True)
    parser.add_argument('--products', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--case', default='visual-controls')
    args = parser.parse_args()
    fixture = json.loads((Path(__file__).resolve().parents[1] / 'fixtures/visual.json').read_text())
    if args.case not in fixture['boards']:
        parser.error('select a visual board from fixtures/visual.json')
    devices = json.loads(sim('list', 'devices', '--json'))['devices']
    if not any(device['udid'] == args.device and device['state'] == 'Booted' for group in devices.values() for device in group):
        parser.error('the selected simulator must be booted')
    args.output.mkdir(parents=True, exist_ok=False)
    report = {'device': args.device, 'case': args.case, 'scope': 'live simulator viewport correctness review', 'runs': {}}
    for side, app in [('oxide', 'OxideBenchIOS'), ('uikit', 'UIKitBenchIOS')]:
        report['runs'][side] = collect(args, side, app)
        (args.output / 'motion.json').write_text(json.dumps(report, indent=2) + '\n')


if __name__ == '__main__':
    main()
