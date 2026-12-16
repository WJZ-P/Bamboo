import tempfile
import unittest
from pathlib import Path

import stress


class StressTests(unittest.TestCase):
    def setUp(self):
        self.run_data = {
            "client": {"tick_intervals": 59, "tps_packets": 20, "from_secs": 30, "to_secs": 90},
            "window": {"cpu_cores": 1.5}, "server": "paper",
        }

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
