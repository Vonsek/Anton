"""Definition checks for the local native desktop stress report."""
import unittest

from scripts.desktop_soak import frame_stats, resource_stats


class DesktopSoakTests(unittest.TestCase):
    def test_intervals_count_rendered_frames_not_extra_layout_passes(self) -> None:
        frames = [
            [0, "project", 0, 800],
            [0, "project", 800, 200],
            [1, "project", 8_000, 900],
            [2, "project", 16_000, 500],
            [3, "project", 40_000, 1_200],
            [4, "home", 2_000_000, 300],
            [5, "home", 2_010_000, 300],
        ]
        project = frame_stats(frames, "project")
        self.assertEqual(project["frames"], 4)
        self.assertEqual(project["fps"], 75)
        self.assertEqual(project["interval_p95_ms"], 24)
        self.assertEqual(project["ui_p50_ms"], 0.9)
        self.assertEqual(project["gaps_250ms"], 0)
        self.assertEqual(frame_stats(frames)["gaps_250ms"], 1)
        self.assertEqual(frame_stats(frames, "home")["fps"], 100)

    def test_repeated_phases_do_not_include_other_views(self) -> None:
        frames = [[n, view, us, 1_000] for n, (view, us) in enumerate([
            ("team", 1_000), ("team", 11_000), ("home", 21_000),
            ("team", 91_000), ("team", 101_000),
        ])]
        self.assertEqual(frame_stats(frames, "team")["fps"], 100)
        self.assertIsNone(frame_stats(frames, "home")["fps"])
        self.assertEqual(frame_stats(frames, "team")["interval_max_ms"], 10)

    def test_windows_ticks_are_100_ns_and_memory_is_in_bytes(self) -> None:
        samples = [[0, 3 * 2**20, 100], [1_000_000, 9 * 2**20, 10_000_100],
                   [2_000_000, 4 * 2**20, 12_000_100]]
        values = resource_stats(samples, 4)
        self.assertEqual(values["machine_cpu_percent"], 15)
        self.assertEqual(values["max_private_mib"], 9)
        self.assertEqual(values["private_delta_mib"], 1)

    def test_steady_memory_uses_separate_minute_windows_after_warmup(self) -> None:
        samples = [[i * 1_000_000, (40 if i < 60 else 97 if i < 130 else 105) * 2**20, i] for i in range(190)]
        samples[-5][1] *= 3
        self.assertNotIn("warm_delta_mib", resource_stats(samples[:174], 4))
        reading = resource_stats(samples, 4)
        self.assertEqual(reading["warm_private_mib"], 97)
        self.assertEqual(reading["final_minute_private_mib"], 105)
        self.assertEqual(reading["warm_delta_mib"], 8)
        self.assertEqual(reading["max_private_mib"], 315)
        self.assertNotIn("warm_delta_mib", resource_stats([samples[0], samples[-1]], 4))

    def test_initial_gaps_remain_visible_next_to_steady_cadence(self) -> None:
        frames = [[0,"home",0,120], [1,"home",70_000,120],
                  [2,"board",32_000_000,1000], [3,"board",32_055_000,1000]]
        summary = frame_stats(frames)
        self.assertEqual(summary["gaps_50ms"],3)
        self.assertEqual(summary["warm_gaps_50ms"],1)
        self.assertEqual(summary["warm_interval_max_ms"],55)
        self.assertIsNone(frame_stats(frames,"home")["warm_interval_max_ms"])

    def test_long_draws_have_an_attributed_phase_for_each_pass(self) -> None:
        from scripts.desktop_soak import slow_draw_stats
        frames = [[5, "home", 0, 40_000], [5, "home", 40_000, 33_000],
                  [6, "home", 150_000, 900]]
        phases = [["frame", 0], ["refresh", 39_000], ["settings", 0],
                  ["services", 40], ["view", 900], ["dialogs", 0]]
        second = [[name, 32_000 if name == "view" else 0] for name, _ in phases]
        slow = [[5, phases], [5, second]]
        self.assertEqual(slow_draw_stats(frames, slow), {"refresh": 1, "view": 1})
        self.assertEqual(slow_draw_stats(frames[-1:], []), {})
        for incomplete in [slow[:1], slow[::-1], [[7, phases], slow[1]], [[5, phases[:-1]], slow[1]]]:
            with self.assertRaises(ValueError):
                slow_draw_stats(frames, incomplete)

    def test_invalid_or_incomplete_captures_are_not_successes(self) -> None:
        with self.assertRaises(ValueError):
            resource_stats([[0, 10, 4]], 4)
        with self.assertRaises(ValueError):
            resource_stats([[0, 10, 4], [1000, 20, 3]], 4)
        with self.assertRaises(ValueError):
            frame_stats([[1, "home", 100, 5], [2, "home", 90, 4]])
