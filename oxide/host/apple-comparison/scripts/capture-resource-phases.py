#!/usr/bin/env python3
"""Capture versioned physical iPhone evidence for a focused workload profile, outside timed acquisition."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import time
import uuid


PHASES = {
    'images-lifecycle': ('images', ('cold-open', 'reveal', 'leave', 'revisit')),
    'local-capacity': ('local', ('idle', 'sparse-10hz', 'burst-30hz', 'burst-60hz', 'settled')),
    'scroll-input': ('scroll', ('initial', 'forward', 'reversed')),
}


def call(*args, cwd=None):
    return subprocess.check_output(list(map(str, args)), text=True, cwd=cwd, timeout=120).strip()


def save(path, data):
    path.write_text(json.dumps(data, indent=2) + '\n')


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def acquire(args, case, names, side, executable, folder):
    def device(*options):
        return call('xcrun', 'devicectl', 'device', *options)

    bundle = f'com.oxide.comparison.{side}benchios'
    run_id = uuid.uuid4().hex
    folder.mkdir()
    def receipt(filename):
        path = folder / filename
        try:
            device('copy', 'from', '--device', args.device, '--domain-type', 'appDataContainer',
                   '--domain-identifier', bundle, '--source', 'Documents/' + filename, '--destination', path)
            data = json.loads(path.read_text())
            return data if data.get('run_id') == run_id else {}
        except (subprocess.CalledProcessError, ValueError):
            return {}

    device('install', 'app', '--device', args.device, executable.parent)
    device('process', 'launch', '--device', args.device, '--terminate-existing', '--', bundle,
           '-oxide-core-case', case, '-oxide-core-mode', 'diagnostic', '-oxide-core-profile', args.profile,
           '-oxide-core-run-id', run_id, '-oxide-core-review-phases')
    captures = {}
    complete_cycle = None
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        before = receipt('core-phase.json')
        phase = before.get('phase')
        key = (before.get('cycle'), phase)
        if phase in names and key not in captures:
            # Allow a display opportunity. Both marker reads must still identify the same phase.
            time.sleep(.25)
            image = folder / f'{key[0]}-{phase}.png'
            device('capture', 'screenshot', '--device', args.device, '--destination', image)
            after = receipt('core-phase.json')
            if before == after:
                captures[key] = {**before, 'path': str(image.resolve()), 'sha256': sha(image)}
        cycles = sorted({cycle for cycle, _ in captures})
        complete_cycle = next((cycle for cycle in cycles if all((cycle, name) in captures for name in names)), None)
        if complete_cycle is not None:
            break
        time.sleep(.18)
    if complete_cycle is None:
        raise RuntimeError(f'{side} did not capture all phases of one run: {list(captures)}')
    while time.monotonic() < deadline:
        result = receipt('core-result.json')
        if result.get('status') == 'diagnostic-complete' and result.get('error') == '':
            save(folder / 'captures.json', list(captures.values()))
            return {name: captures[(complete_cycle, name)] for name in names}
        if result.get('error'):
            raise RuntimeError(result['error'])
        time.sleep(.7)
    raise RuntimeError(f'{side} did not complete phase review')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--profile', choices=PHASES, required=True)
    p.add_argument('--device', required=True)
    p.add_argument('--products', type=Path, required=True, help='Release-iphoneos build products')
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--scroll-captures', type=Path, help='review-only XCTest screenshots and receipt under oxide/ and uikit/; see README')
    args = p.parse_args()
    if (args.profile == 'scroll-input') != bool(args.scroll_captures):
        p.error('--scroll-captures is required only for scroll-input')
    args.output.mkdir(parents=True, exist_ok=False)
    case, names = PHASES[args.profile]
    workspace = Path(__file__).resolve().parents[3]
    source = call('cargo', 'run', '--quiet', '--locked', '-p', 'xtask', '--', 'ios', 'compare-core', '--source-identity', cwd=workspace)
    manifest = {'profile': args.profile, 'device': args.device, 'source_sha256': source,
                'device_binaries': {}, 'cases': {case: {'status': 'review-required', 'repeated_cycles_verified': False, 'checkpoints': []}}}
    evidence = {}
    for side, app in [('oxide', 'OxideBenchIOS'), ('uikit', 'UIKitBenchIOS')]:
        exe = args.products / (app + '.app') / app
        manifest['device_binaries'][side] = sha(exe)
        if args.scroll_captures:
            folder = args.scroll_captures / side
            receipt = json.loads((folder / 'review.json').read_text())
            if (receipt.get('device'), receipt.get('profile'), receipt.get('executable_sha256')) != (args.device, args.profile, sha(exe)) or not receipt.get('run_id'):
                p.error(f'{side} scroll review identity mismatch')
            evidence[side] = {name: {'path': str((folder / (name + '.png')).resolve()),
                                    'sha256': sha(folder / (name + '.png')), 'run_id': receipt['run_id']} for name in names}
        else:
            evidence[side] = acquire(args, case, names, side, exe, args.output / side)
    for name in names:
        manifest['cases'][case]['checkpoints'].append({'name': name, **{side: rows[name] for side, rows in evidence.items()}})
    save(args.output / 'visual-evidence.json', manifest)


if __name__ == '__main__':
    main()
