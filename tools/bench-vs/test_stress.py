import tempfile
import unittest
from pathlib import Path

import bench
import stress
import stress_report


class StressTests(unittest.TestCase):
    def setUp(self):
        self.run_data = {
            "client": {"tick_intervals": 59, "tps_packets": 20, "from_secs": 30, "to_secs": 90},
            "window": {"cpu_cores": 1.5}, "server": "paper",
        }

    def test_stage_time_uses_whole_reports_and_weights_by_tick_count(self):
        lines = ["9.4 entity_compute count=200 mean= 50.0", "11.0 entity_compute count=1 mean= 6.0",
                 "21.0 entity_compute count=3 mean= 2.0", "21.0 entities count=0 mean= 0.0", "21.0 entities samples=20 mean= 5200.0",
                 "22.0 entity_compute count=200 mean= 60.0", "21.0 tick_total samples=20 mean= 12.0"]
        self.assertEqual(stress_report.stage_means(lines, 0, 20),
                         {"entity_compute": 3.0, "tick_total": 12.0})

    def test_folia_region_rate_survives_console_styling(self):
        lines = ["Server Health Report", " - Median Region TPS: \x1b[31m3.55\x1b[0m"]
        report = bench.folia_report(lines)
        self.assertEqual(report["median_region_tps"], 3.55)
        self.assertEqual(report["raw"], lines)

    def test_time_packets_cannot_hide_a_lagging_island(self):
        header = "tick_total samples=200 mean=49.7 p50=50 p95=50 p99=51 max=52"
        away = "island 0    away ticks=100 tps=10 busy mean=99 p50=99 p99=120 max=130"
        parked = "island 0    chunks=675 players=1 entities=260 ticks=200 tps=20 " \
                 "busy mean=4 p50=4 p99=7 max=9"
        self.run_data.update(server="bamboo", scenario="arrays-128-cache")
        self.run_data["client"].update(bot_tps_min=20, bots_with_ticks=1,
                                       watched_changes=[199, 200])
        for lines, expected in [([away], 10), ([away, parked], 15), ([parked], 20)]:
            self.run_data["self_report"] = bench.bamboo_profile([header, *lines])
            self.assertEqual(bench.player_tps(self.run_data), expected)
            self.assertEqual(bench.slowest_tps(self.run_data), expected)
        self.run_data["self_report"] = bench.bamboo_profile([header])
        self.assertIsNotNone(stress.failure(self.run_data, "arrays", 2))
        self.run_data["self_report"] = bench.bamboo_profile([header, away])
        self.assertIsNone(stress.failure(self.run_data, "arrays", 2))
        mixed = bench.bamboo_profile([header, parked, away.replace("island 0", "island 1")])
        self.assertNotIn("single_island_tps", mixed)

    def test_census_brackets_window_and_rejects_a_temporary_loss(self):
        counts = [(t, 2500) for t in range(28, 94, 3)]
        self.run_data["client"]["entity_counts"] = counts
        self.assertIsNone(stress.failure(self.run_data, "crowd", 2500))
        counts[6] = (46, 2499)
        self.assertIsNotNone(stress.failure(self.run_data, "crowd", 2500))
        self.run_data["client"]["entity_counts"] = counts[7:]
        self.assertIsNotNone(stress.failure(self.run_data, "crowd", 2500))

    def test_one_silent_clock_invalidates_the_run(self):
        self.run_data["client"]["watched_changes"] = [400, 400, 399]
        self.assertIsNone(stress.failure(self.run_data, "clocks", 3))
        self.run_data["client"]["watched_changes"][0] = 3
        self.assertIsNotNone(stress.failure(self.run_data, "clocks", 3))

    def test_distinct_outputs_at_each_layer(self):
        clocks = stress.clocks(1600)
        self.assertEqual(len(set(clocks["watch"])), 1600)
        self.assertEqual(len(clocks["commands"]), 8001)

    def test_arrays_keep_outputs_separate(self):
        arrays = stress.arrays(128)
        self.assertEqual(len(set(arrays["watch"])), 128)
        self.assertEqual(len(arrays["commands"]), 769)

    def test_all_adult_spawns_stay_inside_the_glass(self):
        arena = stress.crowd(2500)
        spawns = [s.split() for s in arena["commands"] if s.startswith("summon")]
        self.assertEqual(len(spawns), 2500)
        for _, mob, x, y, z, nbt in spawns:
            self.assertEqual(mob, "minecraft:zombie")
            self.assertTrue(17 < float(x) < 31 and 1 < float(z) < 15)
            self.assertEqual(y, "220")
            self.assertIn("PersistenceRequired:1b", nbt)
            self.assertIn("IsBaby:0b", nbt)

    def test_restore_configs_even_on_failure(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            (directory / "config").mkdir()
            for server, path, initial, mode, value in [
                ("bamboo", "bamboo.toml", "redstone_cache = false\n", "cache", "true"),
                ("paper", "config/paper-world-defaults.yml",
                 "misc:\n  redstone-implementation: VANILLA\n", "ac", "ALTERNATE_CURRENT"),
            ]:
                config = directory / path
                config.write_text(initial)
                with self.assertRaises(RuntimeError):
                    with stress.configuration(directory, server, mode):
                        self.assertIn(value, config.read_text())
                        raise RuntimeError("interrupted")
                self.assertEqual(config.read_text(), initial)


if __name__ == "__main__":
    unittest.main()
