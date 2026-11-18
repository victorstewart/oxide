#!/usr/bin/env python3
"""Reduce an iPhone sixteen-case sweep without inventing cross-framework claims.

The runner keeps raw capture artifacts.  This reducer only joins observations whose
scope and delivery evidence match, and records an explicit unavailable reason for
everything else.  It has no device-control side effects.
"""
import argparse
import json
import statistics
from pathlib import Path

from reduce_core_trace import CASES, distribution, reduce_trace

SPARSE = frozenset(('text', 'local'))


def value_at(mapping, *keys):
    for key in keys:
        if not isinstance(mapping, dict):
            return None
        mapping = mapping.get(key)
    return mapping


def paired_metric(name, oxide, uikit, unit, scope, practical_ratio=.05):
    if not oxide or not uikit:
        return {'name': name, 'status': 'unavailable', 'reason': 'one or both frameworks lack comparable observations',
                'scope': scope, 'unit': unit}
    differences = [left-right for left, right in zip(oxide, uikit)]
    relative = [difference/right for difference, right in zip(differences, uikit) if right]
    result = {'name': name, 'status': 'observational', 'scope': scope, 'unit': unit,
              'oxide': distribution(oxide), 'uikit': distribution(uikit),
              'paired_oxide_minus_uikit': distribution(differences),
              'paired_relative_difference': distribution(relative),
              'practical_margin_ratio': practical_ratio,
              'directional_result': 'not claimed: this sweep has one alternating pair, not a repeated-pair decision protocol'}
    return result


def visual_ok(visual, case):
    entry = visual.get(case, {})
    return entry.get('status') == 'passed' and entry.get('repeated_cycles_verified') is True


def scroll_input_quality(rows):
    required = {'begin': 2, 'move': 4, 'end': 2, 'cancel': 0}
    receipts = {}
    for row in rows:
        directory = row.get('directory')
        if not directory:
            return None, 'scroll-input capture has no retained directory'
        path = Path(directory) / 'scroll-input-receipt.json'
        if not path.is_file():
            return None, 'scroll-input receipt is missing'
        receipt = json.loads(path.read_text())
        phases = receipt.get('phases', {})
        valid = (receipt.get('schema') == 1 and receipt.get('delivered_count', 0) > 0
                 and receipt.get('run_id') == (value_at(row, 'result', 'completion') or {}).get('run_id')
                 and not receipt.get('truncated_offsets') and all(phases.get(name, 0) >= count for name, count in required.items())
                 and len(receipt.get('releases', [])) >= 2 and receipt.get('interruptions', 0) >= 1
                 and len(receipt.get('offsets', [])) >= 4 and receipt.get('final_row', -1) >= 0
                 and receipt.get('settled') is True)
        if not valid:
            return None, 'scroll-input receipt does not meet drag/release/reversal/settle delivery gates'
        receipts[row.get('side')] = receipt
    return receipts, None


def delivery_metric(case, metrics):
    if not metrics.get('valid_capture'):
        return None, 'diagnostic capture is invalid'
    if case == 'scroll':
        latency = metrics.get('input_to_visible_latency_ms')
        if metrics.get('validity', {}).get('input_to_visible_latency', {}).get('valid') and latency and latency.get('count', 0) >= 20:
            return latency.get('p95'), None
        return None, 'real CoreInput timestamps lack an attributable actual presentation'
    if case in SPARSE:
        latency = metrics.get('source_cohort_update_to_present_ms')
        if metrics.get('validity', {}).get('source_cohort_latency', {}).get('valid') and latency:
            return latency.get('p95'), None
        return None, 'per-action source-to-visible latency lacks complete attribution'
    if case.startswith('visual-'):
        coverage = metrics.get('transition_coverage', {})
        latency = metrics.get('transition_latency_ms')
        if latency and latency.get('count', 0) >= 20 and coverage.get('declared_actions') == coverage.get('expected_actions') == coverage.get('attributed_actions'):
            return latency.get('p95'), None
        return None, 'per-action transition latency lacks complete action attribution'
    return None, 'continuous workload has observed cadence only; end-to-end delivery coverage is incomplete'


def resource_phase_metrics(completions):
    """Pair receipt-declared resource phases only when both sides share a phase."""
    phases = {side: {(phase.get('cycle'), phase.get('name')): phase for phase in completion.get('resource_phases', [])
                     if isinstance(phase, dict) and phase.get('name') and isinstance(phase.get('cycle'), int)}
              for side, completion in completions.items()}
    names = [key for key in phases.get('oxide', {}) if key in phases.get('uikit', {})]
    rows = []
    for cycle, name in names:
        ox, ui = phases['oxide'][(cycle, name)], phases['uikit'][(cycle, name)]
        duration = lambda item: max(0, item.get('ended', 0) - item.get('started', 0)) * 1000
        ox_wall, ui_wall = duration(ox), duration(ui)
        ox_cpu, ui_cpu = ox.get('app_cpu_ms'), ui.get('app_cpu_ms')
        ox_wakes, ui_wakes = ox.get('interrupt_wakeups'), ui.get('interrupt_wakeups')
        ox_peak, ui_peak = ox.get('sampled_peak_footprint_bytes'), ui.get('sampled_peak_footprint_bytes')
        ox_settled, ui_settled = ox.get('end_footprint_bytes'), ui.get('end_footprint_bytes')
        expected = (ox.get('expected_updates'), ui.get('expected_updates'))
        submitted = (ox.get('submitted_updates'), ui.get('submitted_updates'))
        rows.append({'phase': name, 'cycle': cycle,
                     'wall_ms': {'oxide': ox_wall, 'uikit': ui_wall, 'oxide_minus_uikit': ox_wall - ui_wall},
                     'cpu_ms_per_second': {'oxide': 1000 * ox_cpu / ox_wall, 'uikit': 1000 * ui_cpu / ui_wall} if None not in (ox_cpu, ui_cpu) and min(ox_wall, ui_wall) > 0 else None,
                     'expected_updates': {'oxide': expected[0], 'uikit': expected[1]},
                     'submitted_updates': {'oxide': submitted[0], 'uikit': submitted[1]},
                     'idle_entry_ms': {side: row.get('deadline_to_link_paused_ms') for side, row in [('oxide', ox), ('uikit', ui)]},
                     'footprint_at_entry_bytes': {side: row.get('start_footprint_bytes') for side, row in [('oxide', ox), ('uikit', ui)]},
                     'cpu_ms': {'oxide': ox_cpu, 'uikit': ui_cpu, 'oxide_minus_uikit': ox_cpu - ui_cpu} if None not in (ox_cpu, ui_cpu) else None,
                     'wakeups_per_s': {'oxide': ox_wakes / (ox_wall / 1000), 'uikit': ui_wakes / (ui_wall / 1000)} if None not in (ox_wakes, ui_wakes) and ox_wall > 0 and ui_wall > 0 else None,
                     'footprint_peak_bytes': {'oxide': ox_peak, 'uikit': ui_peak} if None not in (ox_peak, ui_peak) else None,
                     'footprint_settled_bytes': {'oxide': ox_settled, 'uikit': ui_settled} if None not in (ox_settled, ui_settled) else None,
                     'submission_coverage': {'oxide': submitted[0] / expected[0], 'uikit': submitted[1] / expected[1]} if all(isinstance(value, (int, float)) and value > 0 for value in expected) and all(isinstance(value, (int, float)) for value in submitted) else None})
    return rows


def diagnostic_case(case, runs, visual):
    candidates = [row for row in runs if row.get('case') == case and row.get('mode') == 'diagnostic']
    groups = {}
    for row in candidates:
        groups.setdefault(row.get('attempt'), []).append(row)
    complete = []
    for attempt, rows_for_attempt in groups.items():
        ordered = sorted(rows_for_attempt, key=lambda row: row.get('index', -1))
        if len(ordered) == 2 and [row.get('index') for row in ordered] == [0, 1] and [row.get('side') for row in ordered] == sweep_order(case)[:2] and all(row.get('status') == 'captured' for row in ordered):
            complete.append((attempt, ordered))
    rows = complete[0][1] if len(complete) == 1 else []
    by_side = {row.get('side'): value_at(row, 'result', 'metrics') for row in rows}
    base = {'case': case, 'visual_quality_gate': visual_ok(visual, case), 'diagnostic_runs': len(rows), 'metrics': []}
    if not base['visual_quality_gate']:
        base['status'] = 'correctness-blocked'
        base['reason'] = value_at(visual, case, 'reason') or 'current-run visual/repeated-cycle evidence is incomplete'
        return base
    oxide, uikit = by_side.get('oxide'), by_side.get('uikit')
    if not oxide or not uikit:
        base['status'] = 'diagnostic-unavailable'
        base['reason'] = 'requires one complete matched two-side diagnostic attempt; partial/replacement attempts are not pooled'
        return base
    base['status'] = 'observational'
    if case == 'scroll' and oxide.get('profile') == 'scroll-input':
        receipt, reason = scroll_input_quality(rows)
        base['real_input_quality'] = {'valid': receipt is not None,
                                      'scope': 'raw window-coordinate drag/release/reversal receipt; this does not equate submission with visible presentation',
                                      'reason': reason}
        if receipt is not None:
            base['real_input_quality']['receipts'] = receipt
    ox_delivery, ox_reason = delivery_metric(case, oxide)
    ui_delivery, ui_reason = delivery_metric(case, uikit)
    base['metrics'].append(paired_metric('p95 real-input/action-to-visible latency', [ox_delivery] if ox_delivery is not None else [], [ui_delivery] if ui_delivery is not None else [], 'ms', 'only complete source/action cohorts; continuous cadence is not substituted'))
    if ox_reason or ui_reason:
        base['metrics'][-1]['reason'] = '; '.join(reason for reason in (ox_reason, ui_reason) if reason)
    ox_cpu, ui_cpu = value_at(oxide, 'cpu', 'app_process_running_ms_per_mutation'), value_at(uikit, 'cpu', 'app_process_running_ms_per_mutation')
    cpu_ok = value_at(oxide, 'validity', 'app_process_cpu', 'valid') and value_at(uikit, 'validity', 'app_process_cpu', 'valid')
    base['metrics'].append(paired_metric('process CPU per mutation', [ox_cpu] if cpu_ok and ox_cpu is not None else [], [ui_cpu] if cpu_ok and ui_cpu is not None else [], 'core-ms/mutation', 'PID-owned thread-state Running intervals; independent process CPU observation'))
    ox_memory, ui_memory = value_at(oxide, 'memory', 'sampled_max_bytes'), value_at(uikit, 'memory', 'sampled_max_bytes')
    memory_ok = value_at(oxide, 'memory', 'valid') and value_at(uikit, 'memory', 'valid')
    base['metrics'].append(paired_metric('sampled physical footprint', [ox_memory] if memory_ok else [], [ui_memory] if memory_ok else [], 'bytes', '1 Hz app TASK_VM_INFO physical-footprint samples; sampled maximum is not a guaranteed peak'))
    base['metrics'].append({'name': 'GPU duration', 'status': 'unavailable', 'reason': 'only Oxide exposes completed command-buffer samples; no equivalent UIKit GPU source', 'scope': 'cross-framework GPU comparison requires equivalent completed-frame evidence', 'unit': 'ms'})
    base['metrics'].append({'name': 'deadline / hitch', 'status': 'diagnostic-only', 'oxide': oxide.get('observed_deadline'), 'uikit': uikit.get('observed_deadline'), 'reason': 'observed presentation streams may be incomplete; UIKit hitch classifications are not calibrated for Metal', 'scope': 'no cross-framework missed-frame or hitch claim'})
    completions = {row.get('side'): value_at(row, 'result', 'completion') for row in rows}
    profiles = {side: completion.get('profile', 'baseline') for side, completion in completions.items() if completion}
    if profiles and len(set(profiles.values())) == 1 and next(iter(profiles.values())) != 'baseline':
        base['profile'] = next(iter(profiles.values()))
        base['resource_phases'] = resource_phase_metrics(completions)
        base['resource_phase_scope'] = 'paired receipt-declared phase CPU/wall/wakeup/footprint/submission observations; content-visible claims require separate actual-presentation quality evidence'
    return base


def phase_observations(power):
    names = ('CoreWarmup', 'CoreControlBefore', 'CoreRun', 'CoreDrain', 'CoreControlAfter')
    windows = {window.get('name'): window for window in power.get('windows', [])}
    values = {name: value_at(windows, name, 'battery_percentage_points') for name in names}
    return values if all(value is not None for value in values.values()) else None


def energy_scroll_delivery(row):
    """Reduce same-run scroll delivery; never borrow a diagnostic capture."""
    directory = Path(row.get('directory', ''))
    completion = value_at(row, 'result', 'completion')
    side = row.get('side')
    app = 'OxideBenchIOS' if side == 'oxide' else 'UIKitBenchIOS'
    required = (directory / 'trace.xml', directory / 'trace-toc.xml', directory / 'scroll-input-receipt.json')
    if not completion or not all(path.is_file() for path in required):
        return None, 'same-run trace, TOC, completion, or scroll receipt is missing'
    try:
        receipt = json.loads(required[2].read_text())
        metric = reduce_trace(directory / 'trace.xml', directory / 'trace-toc.xml', app, 'scroll', completion)
    except (OSError, ValueError, json.JSONDecodeError) as error:
        return None, f'same-run scroll delivery reduction failed: {error}'
    phases = receipt.get('phases', {})
    offsets = receipt.get('offsets', [])
    input_coverage = metric.get('input_to_visible_coverage', {})
    receipt_valid = (receipt.get('schema') == 1 and receipt.get('run_id') == completion.get('run_id')
                     and receipt.get('delivered_count', 0) > 0 and phases.get('begin', 0) >= 2
                     and phases.get('move', 0) >= 4 and phases.get('end', 0) >= 2
                     and len(receipt.get('releases', [])) >= 2 and receipt.get('interruptions', 0) >= 1
                     and len(offsets) >= 4 and not receipt.get('truncated_offsets') and receipt.get('settled') is True)
    complete = (metric.get('valid_capture') and receipt_valid and input_coverage.get('valid')
                and input_coverage.get('targeted_inputs') == input_coverage.get('attributed_inputs')
                and not metric.get('missing_presentation_generations') and metric.get('skipped_updates', 0) == 0)
    trajectory = {'event_count': receipt.get('event_count'), 'duration_ns': receipt.get('last_timestamp_ns', 0) - receipt.get('first_timestamp_ns', 0),
                  'final_offset': receipt.get('final_offset'), 'final_row': receipt.get('final_row'), 'settled': receipt.get('settled')}
    return {'valid': complete, 'reason': None if complete else 'same-run issued/missing/skipped/presentation or receipt quality gate failed',
            'trace': metric, 'receipt': receipt, 'trajectory': trajectory}, None


def matched_scroll_trajectory(left, right):
    a, b = left['trajectory'], right['trajectory']
    if not a['settled'] or not b['settled'] or min(a['duration_ns'], b['duration_ns']) <= 0:
        return False
    duration_ratio = max(a['duration_ns'], b['duration_ns']) / min(a['duration_ns'], b['duration_ns'])
    def motion(value):
        receipt = value['receipt']
        offsets = receipt.get('offsets', [])
        values = [item.get('offset') for item in offsets if isinstance(item.get('offset'), (int, float))]
        rows = [item.get('row') for item in offsets if isinstance(item.get('row'), int)]
        if len(values) < 4 or len(rows) < 2: return None
        deltas = [later-earlier for earlier, later in zip(values, values[1:]) if later != earlier]
        return {'excursion': max(values)-min(values), 'reversal': bool(deltas) and deltas[0] > 0 and any(delta < 0 for delta in deltas),
                'rows': (min(rows), max(rows)), 'interruptions': receipt.get('interruptions', 0), 'releases': len(receipt.get('releases', []))}
    ma, mb = motion(left), motion(right)
    if not ma or not mb or not ma['reversal'] or not mb['reversal'] or ma['interruptions'] < 1 or mb['interruptions'] < 1 or ma['releases'] < 2 or mb['releases'] < 2:
        return False
    excursion_ratio = max(ma['excursion'], mb['excursion']) / max(1, min(ma['excursion'], mb['excursion']))
    row_overlap = all(abs(x - y) <= 1 for x, y in zip(ma['rows'], mb['rows']))
    return duration_ratio <= 1.25 and excursion_ratio <= 1.25 and row_overlap


def compare_scroll_delivery(left, right):
    budget = 1000 / 120
    metrics = {}
    for key, path in [('input_to_first_visible_ms', ('input_to_visible_latency_ms',)),
                      ('active_presentation_interval_ms', ('observed_deadline', 'interval_ms'))]:
        ox = value_at(left, 'trace', *path) or {}
        ui = value_at(right, 'trace', *path) or {}
        statistic = 'p95' if min(ox.get('count', 0), ui.get('count', 0)) >= 20 else 'max'
        a, b = ox.get(statistic), ui.get(statistic)
        metrics[key] = {'statistic': statistic, 'oxide': a, 'uikit': b, 'tolerance_ms': budget,
                        'within_margin': a is not None and b is not None and abs(a - b) <= budget}
    trajectory_ok = matched_scroll_trajectory(left, right)
    refresh_ok = all(value_at(item, 'trace', 'refresh', 'requested_fps') == 120
                     and (value_at(item, 'trace', 'refresh', 'display_link_scheduled_120hz_ticks') or 0) > 0 for item in (left, right))
    return {'matched': bool(left['valid'] and right['valid'] and refresh_ok and trajectory_ok
                            and all(item['within_margin'] for item in metrics.values())),
            'matched_trajectory': trajectory_ok, 'native_refresh_observed': refresh_ok, 'delivery_metrics': metrics}


def sweep_order(case):
    return ['oxide', 'uikit', 'uikit', 'oxide'] if CASES.index(case) % 2 == 0 else ['uikit', 'oxide', 'oxide', 'uikit']


def energy_attempt(case, rows):
    attempts = {}
    for row in rows:
        attempts.setdefault(row.get('attempt'), []).append(row)
    complete = []
    for attempt, group in attempts.items():
        ordered = sorted(group, key=lambda row: row.get('index', -1))
        if len(ordered) != 4 or [row.get('index') for row in ordered] != [0, 1, 2, 3]:
            continue
        sides = [row.get('side') for row in ordered]
        if sides != sweep_order(case):
            continue
        powers = [value_at(row, 'result', 'power') for row in ordered]
        completions = [value_at(row, 'result', 'completion') for row in ordered]
        if not all(row.get('status') == 'captured' and power and power.get('valid_energy') for row, power in zip(ordered, powers)):
            continue
        observations = [phase_observations(power) for power in powers]
        if any(value is None for value in observations):
            continue
        complete.append((attempt, ordered, observations, completions))
    return complete, len(attempts)


def energy_case(case, runs, diagnostic):
    rows = [row for row in runs if row.get('case') == case and row.get('mode') == 'energy']
    groups, attempt_count = energy_attempt(case, rows)
    result = {'case': case, 'captured_energy_runs': len(rows), 'scope': 'whole-device Power Profiler battery-percentage-points; never app-attributed'}
    if len(groups) != 1:
        result.update(status='unavailable', reason='requires exactly one complete ordered four-capture energy attempt; partial/replacement attempts are never pooled')
        return result
    attempt, ordered, observations, completions = groups[0]
    oxide = [value for row, value in zip(ordered, observations) if row['side'] == 'oxide']
    uikit = [value for row, value in zip(ordered, observations) if row['side'] == 'uikit']
    profile = {completion.get('profile', 'baseline') for completion in completions if completion}
    quality, quality_evidence = False, None
    if profile == {'scroll-input'}:
        reduced = [energy_scroll_delivery(row) for row in ordered]
        if all(value is not None and reason is None for value, reason in reduced):
            values = [value for value, _ in reduced]
            pairs = ((values[0], values[1]), (values[3], values[2])) if ordered[0]['side'] == 'oxide' else ((values[1], values[0]), (values[2], values[3]))
            comparisons = [{'oxide': left, 'uikit': right, **compare_scroll_delivery(left, right)} for left, right in pairs]
            quality = all(pair['matched'] for pair in comparisons)
            quality_evidence = {'pairs': comparisons}
        else:
            quality_evidence = {'reason': '; '.join(reason or 'unknown reduction failure' for _, reason in reduced)}
    phase_power = {side: {phase: distribution([run[phase] for run in values])
                          for phase in ('CoreWarmup', 'CoreControlBefore', 'CoreRun', 'CoreDrain', 'CoreControlAfter')}
                   for side, values in (('oxide', oxide), ('uikit', uikit))}
    pairs = []
    for start in (0, 2):
        sides = {row['side']: data for row, data in zip(ordered[start:start + 2], observations[start:start + 2])}
        delta = sides['oxide']['CoreRun'] - sides['uikit']['CoreRun']
        drift = {side: abs(data['CoreControlAfter'] - data['CoreControlBefore']) * (120 / 30) for side, data in sides.items()}
        pairs.append({'oxide_minus_uikit_active_points': delta, 'before_after_control_spread_scaled_to_active_points': drift})
    result.update(attempt=attempt, complete_quartets=len(groups), retained_attempt_count=attempt_count, paired_active_energy=pairs, phase_battery_percentage_points=phase_power,
                  phase_scope='per-phase whole-device battery-percentage-points; CoreRun, drain, and pre/post controls are reported without subtraction or app attribution',
                  status='observational' if quality else 'quality-unavailable',
                  delivery_quality_gate=quality,
                  delivery_quality_evidence=quality_evidence,
                  reason=None if quality else 'energy is retained, but contemporaneous complete delivered-quality evidence is unavailable; no efficiency claim')
    return result


def summarize(directory):
    directory = Path(directory)
    runs = json.loads((directory / 'runs.json').read_text())
    identity = json.loads((directory / 'identity.json').read_text())
    visual = identity.get('visual', identity.get('visual_evidence', {})).get('cases', {})
    selected = tuple(identity.get('protocol', {}).get('cases', CASES))
    selected = tuple(case for case in selected if case in CASES)
    diagnostics = [diagnostic_case(case, runs, visual) for case in selected]
    diagnostic_by_case = {row['case']: row for row in diagnostics}
    energy = [energy_case(case, runs, diagnostic_by_case[case]) for case in selected]
    result = {'schema_version': 1, 'selected_cases': selected, 'scope': 'selected physical iPhone cases only; no general renderer-superiority claim',
              'diagnostic_cases': diagnostics, 'energy_cases': energy,
              'limitations': ['continuous workloads have observed cadence only unless every source update is attributable',
                              'GPU and UIKit hitch classifications are not cross-framework comparable',
                              'energy is whole-device and requires contemporaneous complete delivered-quality evidence']}
    (directory / 'scorecard.json').write_text(json.dumps(result, indent=2) + '\n')
    lines = ['# iPhone selected-case scorecard', '', result['scope'], '', '| Case | Diagnostic | Energy |', '| --- | --- | --- |']
    for diagnostic, power in zip(diagnostics, energy):
        lines.append(f"| {diagnostic['case']} | {diagnostic['status']} | {power['status']} |")
    for diagnostic in diagnostics:
        if not diagnostic.get('resource_phases'):
            continue
        lines += ['', f"## {diagnostic['case']} resource phases", '', diagnostic['resource_phase_scope'], '',
                  '| Phase | Oxide wall ms | UIKit wall ms | Oxide CPU ms | UIKit CPU ms | Oxide wakeups/s | UIKit wakeups/s | Oxide submitted/expected | UIKit submitted/expected |',
                  '| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |']
        for phase in diagnostic['resource_phases']:
            cpu, wakeups, coverage = phase.get('cpu_ms') or {}, phase.get('wakeups_per_s') or {}, phase.get('submission_coverage') or {}
            wall = phase['wall_ms']
            lines.append(f"| {phase['phase']} (cycle {phase['cycle']}) | {wall['oxide']} | {wall['uikit']} | {cpu.get('oxide', 'unavailable')} | {cpu.get('uikit', 'unavailable')} | {wakeups.get('oxide', 'unavailable')} | {wakeups.get('uikit', 'unavailable')} | {coverage.get('oxide', 'unavailable')} | {coverage.get('uikit', 'unavailable')} |")
    for power in energy:
        phases = power.get('phase_battery_percentage_points')
        if not phases:
            continue
        lines += ['', f"## {power['case']} whole-device phase energy", '', power['phase_scope'], '',
                  '| Phase | Oxide battery percentage points (p50) | UIKit battery percentage points (p50) |',
                  '| --- | ---: | ---: |']
        for phase in ('CoreWarmup', 'CoreControlBefore', 'CoreRun', 'CoreDrain', 'CoreControlAfter'):
            lines.append(f"| {phase} | {phases['oxide'][phase]['p50']} | {phases['uikit'][phase]['p50']} |")
    lines += ['', 'Metrics marked observational retain paired distributions and practical margins, but this one-pair alternating sweep makes no directional result.', '', *[f'- {item}' for item in result['limitations']], '']
    (directory / 'scorecard.md').write_text('\n'.join(lines))
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sweep', required=True)
    args = parser.parse_args()
    summarize(args.sweep)


if __name__ == '__main__':
    main()
