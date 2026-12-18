import json
import tempfile
import unittest
from pathlib import Path

import array_limits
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

    def test_an_active_circuit_cannot_hide_a_shutdown_timeout(self):
        self.run_data["client"]["watched_changes"] = [400, 400]
        self.run_data.update(stop_secs=bench.STOP_TIMEOUT + 0.2)
        self.assertIsNotNone(stress.failure(self.run_data, "clocks", 2))
        self.run_data.update(stop_secs=1, exit_code=-9)
        self.assertIsNotNone(stress.failure(self.run_data, "clocks", 2))
        self.run_data.update(exit_code=0)
        self.assertIsNone(stress.failure(self.run_data, "clocks", 2))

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
        full = stress.arrays(stress.MAX_ARRAYS)
        self.assertEqual(full["commands"][:769], arrays["commands"])
        core = stress.arrays(2560)
        self.assertEqual(full["commands"][:len(core["commands"])], core["commands"])
        self.assertEqual(len(set(full["watch"])), stress.MAX_ARRAYS)
        for watch in full["watch"][2560:]:
            x, _, z = map(int, watch.split(","))
            self.assertIn(abs(z - 8), (81, 99))
            self.assertLessEqual(max(abs(x - 24), abs(x - 40), abs(z - 8) + 7), 7 * 16)
        self.assertEqual({int(p.split(",")[1]) for p in full["watch"]}, set(range(120, 316, 5)))
        # The bot at (24, 200, 8) stays in the gap between adjacent grids.
        for watch in full["watch"]:
            x, y, z = map(int, watch.split(","))
            if y in (200, 205):
                self.assertFalse(x - 16 <= 24 <= x + 1 and abs(z - 8) <= 7)

    def test_peak_tracks_consecutive_samples_only_inside_the_window(self):
        sampler = object.__new__(bench.Sampler)
        sampler.rows = [{"t": t, "server": (1024, t)} for t in range(8)]
        sampler.footprints = []
        sampler.system = [(t, busy, 100-busy) for t, busy in enumerate([100, 5, 20, 50, 75, 65, 25, 100])]
        window = sampler.window(1, 6)
        self.assertEqual(window["system_busy_peak_pct"], 75)
        self.assertEqual(window["system_busy_5s_peak_pct"], (20+50+75+65+25)/5)

    def test_redstone_load_needs_cpu_headroom_throughout_the_window(self):
        self.run_data.update(noise_pct=42)
        self.assertIsNotNone(stress.resource_error(self.run_data, "arrays"))
        self.run_data["window"]["system_busy_5s_peak_pct"] = 75
        self.assertIsNone(stress.resource_error(self.run_data, "arrays"))
        self.assertIsNotNone(stress.resource_error(self.run_data, "crowd"))
        self.run_data["window"]["system_busy_5s_peak_pct"] = 92
        self.assertIsNotNone(stress.resource_error(self.run_data, "arrays"))
        self.run_data.update(noise_pct=51)
        self.run_data["window"]["system_busy_5s_peak_pct"] = 65
        self.assertIsNotNone(stress.resource_error(self.run_data, "clocks"))

    def test_capacity_requires_all_rounds_below_target_and_brackets_each_server(self):
        def group(n, rates):
            return {"count": n, "cases": [
                {"server": server, "mode": mode, "median_tps": rate,
                 "runs": [{"round": i + 1, "tps": rate} for i in range(3)]}
                for (server, mode), rate in zip(array_limits.MODES.items(), rates)]}
        base = group(128, [20, 20, 20])
        high = group(512, [17, 15, 12])
        self.assertEqual(array_limits.next_count([base]), 512)
        self.assertEqual(array_limits.next_count([base, high]), 256)
        self.assertEqual(array_limits.next_count([base, high], minimum_peak=1024), 1024)
        high["cases"][0]["runs"][0]["tps"] = 19.90
        self.assertEqual(array_limits.next_count([base, high]), 1024)
        with self.assertRaises(ValueError):
            array_limits.next_count([base, group(stress.MAX_ARRAYS, [20, 1, 2])])
        groups = [base, group(256, [20, 20, 19]), group(320, [20, 18, 16]),
                  group(384, [19, 16, 15]), group(512, [17, 15, 12])]
        self.assertEqual(array_limits.next_count(groups), 192)
        groups.append(group(192, [20, 20, 20]))
        self.assertIsNone(array_limits.next_count(groups))
        groups[-1]["cases"][1]["runs"].pop()
        with self.assertRaises(ValueError):
            array_limits.next_count(groups)
        groups[-1]["cases"].pop(1)
        with self.assertRaises(ValueError):
            array_limits.next_count(groups)

    def test_collect_only_completed_capacity_groups(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for n in (192, 256, 320):
                for server, mode in array_limits.MODES.items():
                    for index in (1, 2, 3):
                        if n == 320 and index == 3:
                            continue
                        scenario = f"arrays-{n}-{mode}"
                        folder = root / scenario / server / f"round-{index}"
                        folder.mkdir(parents=True)
                        record = dict(self.run_data, accepted=True, scenario=scenario, server=server,
                                      self_report={"single_island_tps": 20} if server == "bamboo" else {},
                                      round=index, attempt=1, noise_pct=5)
                        record["window"].update(rss_mib_peak=500, span_secs=60)
                        record["client"].update(watched_changes=[400] * n)
                        (folder / "result.json").write_text(json.dumps(record))
            groups = stress_report.collect(root, optimized=True, counts={("arrays", 192), ("arrays", 256)})
            self.assertEqual([g["count"] for g in groups], [192, 256])
            self.assertEqual([len(g["cases"]) for g in groups], [3, 3])
            with self.assertRaises(ValueError):
                stress_report.collect(root, optimized=True)
            with self.assertRaises(ValueError):
                stress_report.collect(root, optimized=True, counts={("arrays", 256), ("arrays", 512)})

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
