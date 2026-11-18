#!/usr/bin/env python3
"""Relocate one Xcode-generated UI test plan and arm its driver for an existing run."""
import argparse
import pathlib
import plistlib


def resolve_products(value, products):
    if isinstance(value, str):
        return value.replace('__TESTROOT__', str(products))
    if isinstance(value, dict):
        return {key: resolve_products(item, products) for key, item in value.items()}
    if isinstance(value, list):
        return [resolve_products(item, products) for item in value]
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=pathlib.Path)
    parser.add_argument('output', type=pathlib.Path)
    parser.add_argument('side', choices=('oxide', 'uikit'))
    parser.add_argument('run_id')
    parser.add_argument('--direct', action='store_true', help='run a standalone input check')
    parser.add_argument('--visual-review', action='store_true', help='retain screenshots during standalone review')
    args = parser.parse_args()
    if args.visual_review and not args.direct:
        parser.error('screenshots require a standalone run')
    plan = resolve_products(plistlib.loads(args.source.read_bytes()), args.source.resolve().parent)
    targets = [plan.get('CoreComparisonUITests', {})]
    for config in plan.get('TestConfigurations', []):
        targets.extend(config.get('TestTargets', []))
    targets = [target for target in targets if target.get('BlueprintName') == 'CoreComparisonUITests' and target.get('IsUITestBundle')]
    if not targets:
        parser.error('the test plan must contain the built CoreComparisonUITests UI test target')
    for target in targets:
        target.setdefault('EnvironmentVariables', {}).update(
            OXIDE_CORE_ARM_DRIVER='0' if args.direct else '1', OXIDE_CORE_VISUAL_REVIEW='1' if args.visual_review else '0', OXIDE_CORE_RUN_ID=args.run_id,
            OXIDE_SCROLL_INPUT_RUN_ID=args.run_id, OXIDE_SCROLL_INPUT_BUNDLE=f'com.oxide.comparison.{args.side}benchios')
    with args.output.open('xb') as stream:
        plistlib.dump(plan, stream)


if __name__ == '__main__':
    main()
