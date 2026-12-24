import { test } from "node:test";
import assert from "node:assert/strict";
import { attemptScale, compareScale, domain, formatFullNumber, formatNumber, formatTick, fraction, stepValues } from "./work/chart.ts";
import type { Point } from "./work/chart.ts";

const point = (value: number, outcome: Point["outcome"]): Point => ({ value, outcome, label: "", note: null });
test("steps follow kept attempts, not dropped or open attempts", () => {
  assert.deepEqual(stepValues([point(420, "dropped"), point(310, "kept"), point(318, "dropped"), point(240, "kept"), point(148, "open")]), [420, 310, 310, 240, 240]);
  assert.deepEqual(stepValues([]), []);
  assert.deepEqual(stepValues([point(-3, null)]), [-3]);
});
test("domains include goal, negative values and zero for bars", () => {
  assert.deepEqual(domain([-4, 2], 100), [-4, 100]);
  assert.deepEqual(domain([4, 5], null, true), [0, 5]);
  assert.deepEqual(domain([0], null), [-1, 1]);
  const [min, max] = domain([5, 5], null);
  assert.ok(min < 5 && max > 5);
  assert.equal(fraction(0, -1e308, 1e308), 0.5);
  assert.equal(fraction(1e308, -1e308, 1e308), 1);
});
test("numbers are brief without losing tiny values", () => {
  assert.equal(formatNumber(-0), "0");
  assert.equal(formatNumber(1234.567), "1,234.567");
  assert.equal(formatNumber(12345), "12,345");
  assert.equal(formatNumber(123456), "123,456");
  assert.equal(formatNumber(1234567), "1,234,567");
  assert.equal(formatNumber(0.1 + 0.2), "0.3");
  assert.equal(formatNumber(0.00001234), "0.00001234");
  assert.equal(formatNumber(0.00000012), "1.2e-7");
  assert.equal(formatNumber(1e15), "1e15");
  assert.equal(formatNumber(-2.125), "-2.125");
});

test("attempt scales use round ticks and a zero baseline without squeezing small changes", () => {
  const scale = attemptScale([420, 310, 318, 240, 148], 200);
  assert.deepEqual(scale.ticks, [0, 200, 400]);
  assert.equal(scale.min, 0);
  assert.ok(scale.max > 420);
  const close = attemptScale([1000, 1001], null);
  assert.ok(close.min > 900 && close.min < 1000);
  assert.ok(close.max > 1001);
  assert.ok(close.ticks.every((tick, i) => !i || tick > close.ticks[i - 1]));
  const negatives = attemptScale([-20, -10], -5);
  assert.ok(negatives.min < -20 && negatives.max > -5);
  assert.ok(negatives.ticks.every(tick => Number.isFinite(tick)));
  const zero = attemptScale([0, 5], null);
  assert.ok(zero.min < 0 && zero.max > 5 && zero.ticks.includes(0));
  const equal = attemptScale([5, 5], null);
  assert.ok(equal.min < 5 && equal.max > 5 && equal.ticks.includes(5));
  const tiny = attemptScale([1e-10, 2e-10], null);
  assert.ok(tiny.min <= 0 && tiny.max > 2e-10 && tiny.ticks.length >= 2);
  const huge = attemptScale([-1e308, 1e308], null);
  assert.ok(Number.isFinite(huge.min) && Number.isFinite(huge.max));
});

test("axis labels abbreviate large values while distinguishing close ticks", () => {
  assert.equal(formatTick(1e9, 5e8), "1B");
  assert.equal(formatTick(2.5e6, 5e5), "2.5M");
  assert.notEqual(formatTick(1000000001, 1), formatTick(1000000002, 1));
  assert.notEqual(formatTick(1.000001, 0.000001), formatTick(1.000002, 0.000001));
  assert.equal(formatFullNumber(1000000001), "1,000,000,001");
  assert.equal(formatFullNumber(1e15), "1,000,000,000,000,000");
  assert.equal(formatFullNumber(1.23456789e-10), "1.23456789e-10");
});

test("the longest bar does not look like a full score", () => {
  assert.deepEqual(compareScale([13, 16], null), [0, 20]);
  assert.deepEqual(compareScale([13, 16], 25), [0, 30]);
  assert.deepEqual(compareScale([-4, 7], null), [-5, 10]);
  assert.deepEqual(compareScale([0, 0], null), [-1, 1]);
  assert.ok(compareScale([1e308, -1e308], null).every(Number.isFinite));
});
