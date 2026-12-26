import assert from "node:assert/strict";
import test from "node:test";

import {
  bacnetRuntimeReadbackBaseline,
  bacnetRuntimeReadbackMatches,
  bacnetRuntimeReadbackErrorIsRetryable,
  bacnetRuntimeSnapshotCanReplace,
} from "../bacnet-runtime-readback.js";

const snapshot = (sequence, value, generation = 7, quality = "Good") => ({
  generation,
  points: [{ point_id: "zone.temp", value: { sequence, value, generation, quality } }],
});

test("BACnet runtime baseline requires a generation and a sequenced sample", () => {
  assert.deepEqual(bacnetRuntimeReadbackBaseline(snapshot(12, 21.5), "zone.temp"), {
    generation: 7,
    sequence: 12,
  });
  assert.equal(bacnetRuntimeReadbackBaseline(snapshot(12, 21.5), "missing"), null);
  assert.equal(bacnetRuntimeReadbackBaseline({ generation: 7, points: [] }, "zone.temp"), null);
  assert.equal(bacnetRuntimeReadbackBaseline({ generation: null, points: [] }, "zone.temp"), null);
});

test("BACnet runtime readback requires a newer sample in the same generation", () => {
  const baseline = { generation: 7, sequence: 12 };
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(12, 22), "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, 22, 8), "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, 21.5), "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, 22), "zone.temp", 22, baseline), true);
  // Engineering API serializes PointQuality as lowercase strings.
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, 22, 7, "good"), "zone.temp", 22, baseline), true);
  assert.equal(bacnetRuntimeReadbackMatches({
    generation: 7,
    points: [{ point_id: "zone.temp", value: { sequence: 13, value: 22, generation: 7, quality: "Bad" } }],
  }, "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches({
    generation: 7,
    points: [{ point_id: "zone.temp", value: { sequence: 13, value: 22, generation: 7, quality: "CommLost" } }],
  }, "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches({
    generation: 7,
    points: [{ point_id: "zone.temp", value: { sequence: 13, value: 22, generation: 7, quality: "Uncertain" } }],
  }, "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches({
    generation: 7,
    points: [{ point_id: "zone.temp", value: { sequence: 13, value: 22, generation: 8, quality: "Good" } }],
  }, "zone.temp", 22, baseline), false);
});

test("BACnet REAL readback tolerates float serialization noise only", () => {
  const baseline = { generation: 7, sequence: 12 };
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, 22.000001), "zone.temp", 22, baseline), true);
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, 22.1), "zone.temp", 22, baseline), false);
  assert.equal(bacnetRuntimeReadbackMatches(snapshot(13, true), "zone.temp", 1, baseline), false);
});

test("BACnet runtime snapshots cannot roll back generation or point sequence", () => {
  const current = {
    generation: 7,
    application_revision: 4,
    station_revision: 9,
    points: [{ point_id: "zone.temp", value: { generation: 7, sequence: 20, value: 21.5, quality: "good" } }],
  };
  const incoming = sequence => ({
    ...current,
    points: [{ point_id: "zone.temp", value: { generation: 7, sequence, value: 22, quality: "good" } }],
  });
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, incoming(19)), false);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, incoming(20)), false);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, incoming(21)), true);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, { ...incoming(21), generation: 6 }), false);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, {
    ...incoming(1),
    generation: 8,
    points: [{ point_id: "zone.temp", value: { generation: 8, sequence: 1, value: 22, quality: "good" } }],
  }), true);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, {
    ...incoming(1), generation: 8,
  }), false, "new generation cannot carry a sample from the previous generation");
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, {
    ...incoming(1),
    generation: 8,
    points: [
      { point_id: "zone.temp", value: { generation: 8, sequence: 1, value: 22, quality: "good" } },
      { point_id: "zone.temp", value: { generation: 8, sequence: 2, value: 23, quality: "good" } },
    ],
  }), false, "duplicate point identities make a snapshot ambiguous");
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, {
    ...incoming(1), generation: 8, station_revision: 8,
  }), false);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, {
    ...current,
    points: [{ point_id: "zone.temp", value: { ...current.points[0].value, value: 99 } }],
  }), false);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, { ...incoming(21), station_revision: 8 }), false);
  assert.equal(bacnetRuntimeSnapshotCanReplace(current, {
    ...current,
    points: [{ point_id: "zone.temp", value: null }],
  }), false);
});

test("BACnet runtime readback retries transient API failures only", () => {
  assert.equal(bacnetRuntimeReadbackErrorIsRetryable(new Error("socket reset")), true);
  assert.equal(bacnetRuntimeReadbackErrorIsRetryable({ status: 503 }), true);
  assert.equal(bacnetRuntimeReadbackErrorIsRetryable({ status: 401 }), false);
  assert.equal(bacnetRuntimeReadbackErrorIsRetryable({ status: 403 }), false);
  assert.equal(bacnetRuntimeReadbackErrorIsRetryable({ status: 404 }), false);
  assert.equal(bacnetRuntimeReadbackErrorIsRetryable({ name: "AbortError" }), false);
});
