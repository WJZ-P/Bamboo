import { readFileSync } from "node:fs";
import test from "node:test";
import assert from "node:assert/strict";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../../site/rank.js", import.meta.url), "utf8");
const rank = runInNewContext(source + "\nperformanceRanks");
const decimals = (value) => value.toFixed(2);
const mib = (value) => Math.round(value).toLocaleString("en");

test("rank the displayed scores, ignoring unavailable entries", () => {
  assert.deepEqual(rank([20, 3.7, 3.56], "higher", decimals), [1, 2, 3]);
  assert.deepEqual(rank([2.29, 1.12, 1.13], "lower", decimals), [3, 1, 2]);
  assert.deepEqual(rank([838, 1772, 1624], "lower", mib), [1, 3, 2]);
  assert.deepEqual(rank([null, 1, 0], "lower", decimals), [null, 2, 1]);
  assert.deepEqual(rank([4, 1, 3, 2], "lower", decimals), [4, 1, 3, 2]);
});

test("ties share a color even when raw data differs", () => {
  assert.deepEqual(rank([19.999, 20.0004, 20], "higher", decimals), [1, 1, 1]);
  assert.deepEqual(rank([20, 20.0003, 19.85], "higher", decimals), [1, 1, 3]);
  assert.deepEqual(rank([999.6, 830, 1000.3], "lower", mib), [2, 1, 2]);
});
