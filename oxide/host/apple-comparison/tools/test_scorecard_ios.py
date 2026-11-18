import json
import tempfile
import unittest
from pathlib import Path

from scorecard_ios import compare_scroll_delivery, energy_case, matched_scroll_trajectory, summarize, valid_scroll_input_receipt
from reduce_core_trace import summarize as summarize_legacy


class ScorecardTests(unittest.TestCase):
   def power(self):
      return {'valid_energy': True, 'windows': [
         {'name': name, 'battery_percentage_points': 1.0}
         for name in ('CoreWarmup', 'CoreControlBefore', 'CoreRun', 'CoreDrain', 'CoreControlAfter')]}

   def row(self, side, index, attempt=0, valid=True):
      return {'case': 'images', 'mode': 'energy', 'side': side, 'index': index, 'attempt': attempt,
              'status': 'captured' if valid else 'acquisition-failed',
              'result': {'power': self.power(), 'completion': {'energy_delivery_quality': False}}}

   def test_energy_does_not_borrow_diagnostic_delivery_quality(self):
      rows = [self.row('oxide', 0), self.row('uikit', 1), self.row('uikit', 2), self.row('oxide', 3)]
      result = energy_case('images', rows, {'status': 'observational', 'metrics': [{'name': 'p95 real-input/action-to-visible latency', 'status': 'observational'}]})
      self.assertEqual(result['status'], 'quality-unavailable')
      self.assertFalse(result['delivery_quality_gate'])
      self.assertIn('CoreRun', result['phase_battery_percentage_points']['oxide'])

   def test_energy_rejects_partial_or_mixed_attempts(self):
      partial = [self.row('oxide', 0), self.row('uikit', 1), self.row('uikit', 2), self.row('oxide', 3), self.row('oxide', 0, attempt=1)]
      # A complete ordered quartet can stand alone. No entries from another attempt are pooled.
      self.assertEqual(energy_case('images', partial, {})['attempt'], 0)
      self.assertEqual(energy_case('images', partial[:-2] + [partial[-1]], {})['status'], 'unavailable')
      mismatched = [self.row('oxide', 0), self.row('uikit', 1), self.row('oxide', 2), self.row('oxide', 3)]
      self.assertEqual(energy_case('images', mismatched, {})['status'], 'unavailable')

   def test_selected_subset_does_not_emit_all_sixteen_cases(self):
      with tempfile.TemporaryDirectory() as temp:
         root = Path(temp)
         (root / 'identity.json').write_text(json.dumps({'protocol': {'cases': ['text']}, 'visual': {'cases': {'text': {'status': 'passed', 'repeated_cycles_verified': True}}}}))
         (root / 'runs.json').write_text('[]')
         result = summarize(root)
         self.assertEqual(result['selected_cases'], ('text',))
         self.assertEqual(len(result['diagnostic_cases']), 1)

   def test_legacy_summary_honors_sixteen_cases_and_a_subset(self):
      with tempfile.TemporaryDirectory() as temp:
         root = Path(temp)
         visual = {case: {'status': 'passed'} for case in (
            'shapes', 'text', 'images', 'local', 'animation', 'scroll', 'visual-controls', 'visual-editing',
            'visual-typography', 'visual-composition', 'visual-layout', 'visual-pickers', 'visual-opacity',
            'visual-images', 'visual-geometry', 'visual-editing-edges')}
         (root / 'runs.json').write_text('[]')
         (root / 'identity.json').write_text(json.dumps({'protocol': {'cases': list(visual)}, 'visual_evidence': {'cases': visual}}))
         summarize_legacy(root)
         self.assertEqual(len(json.loads((root / 'scorecard.json').read_text())), 16)
         (root / 'identity.json').write_text(json.dumps({'protocol': {'cases': ['scroll']}, 'visual_evidence': {'cases': visual}}))
         summarize_legacy(root)
         self.assertEqual([row['case'] for row in json.loads((root / 'scorecard.json').read_text())], ['scroll'])

   def test_scroll_trajectory_rejects_same_sign_without_reversal(self):
      def value(offsets):
         return {'trajectory': {'settled': True, 'duration_ns': 1_000_000_000}, 'receipt': {'offsets': offsets, 'interruptions': 1, 'releases': [{}, {}]}}
      forward = value([{'offset': n, 'row': n} for n in (0, 4, 8, 12)])
      reversed_motion = value([{'offset': n, 'row': abs(n)} for n in (0, 8, 3, 0)])
      self.assertFalse(matched_scroll_trajectory(forward, forward))
      self.assertTrue(matched_scroll_trajectory(reversed_motion, reversed_motion))

   def test_two_drag_receipt_requires_exact_terminal_phases_and_releases(self):
      receipt = {'schema': 1, 'run_id': 'run', 'delivered_count': 8, 'truncated_offsets': False,
                 'phases': {'begin': 2, 'move': 4, 'end': 2, 'cancel': 0}, 'releases': [{}, {}],
                 'interruptions': 1, 'offsets': [{}, {}, {}, {}], 'final_row': 0, 'settled': True}
      self.assertTrue(valid_scroll_input_receipt(receipt, 'run'))
      for key, value in (('begin', 1), ('begin', 3), ('end', 1), ('end', 3), ('cancel', 1)):
         rejected = json.loads(json.dumps(receipt))
         rejected['phases'][key] = value
         self.assertFalse(valid_scroll_input_receipt(rejected, 'run'), key)
      missing_cancel = json.loads(json.dumps(receipt))
      del missing_cancel['phases']['cancel']
      self.assertFalse(valid_scroll_input_receipt(missing_cancel, 'run'))
      one_release = json.loads(json.dumps(receipt))
      one_release['releases'] = [{}]
      self.assertFalse(valid_scroll_input_receipt(one_release, 'run'))
      extra_release = json.loads(json.dumps(receipt))
      extra_release['releases'].append({})
      self.assertFalse(valid_scroll_input_receipt(extra_release, 'run'))
      for malformed in (None, {'first': {}, 'second': {}}):
         rejected = json.loads(json.dumps(receipt))
         rejected['releases'] = malformed
         self.assertFalse(valid_scroll_input_receipt(rejected, 'run'))

   def test_equal_rows_with_different_delivery_are_not_equal_quality(self):
      import copy
      side = {'valid': True, 'trajectory': {'settled': True, 'duration_ns': 1000000000},
              'receipt': {'offsets': [{'offset': n, 'row': n} for n in (0, 7, 4, 0)], 'interruptions': 1, 'releases': [{}, {}]},
              'trace': {'refresh': {'requested_fps': 120, 'display_link_scheduled_120hz_ticks': 100},
                        'input_to_visible_latency_ms': {'count': 30, 'p95': 12},
                        'observed_deadline': {'interval_ms': {'count': 100, 'p95': 9}}}}
      self.assertTrue(compare_scroll_delivery(side, side)['matched'])
      delayed = copy.deepcopy(side)
      delayed['trace']['input_to_visible_latency_ms']['p95'] = 50
      self.assertFalse(compare_scroll_delivery(side, delayed)['matched'])


if __name__ == '__main__':
   unittest.main()
