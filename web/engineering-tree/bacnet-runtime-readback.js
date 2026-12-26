export function bacnetRuntimeReadbackBaseline(snapshot, pointId) {
  if (!snapshot || !Array.isArray(snapshot.points) || !Number.isSafeInteger(snapshot.generation)) {
    return null;
  }
  const sample = snapshot.points.find(point => point?.point_id === pointId)?.value;
  if (!sample || !Number.isSafeInteger(sample.sequence)) return null;
  return { generation: snapshot.generation, sequence: sample.sequence };
}

export function bacnetRuntimeReadbackMatches(snapshot, pointId, expectedValue, baseline) {
  if (!snapshot || !Array.isArray(snapshot.points) || !baseline
      || snapshot.generation !== baseline.generation) return false;
  const sample = snapshot.points.find(point => point?.point_id === pointId)?.value;
  if (!sample || !Number.isSafeInteger(sample.sequence) || sample.sequence <= baseline.sequence
      || sample.generation !== baseline.generation
      // The Engineering API normalizes Station quality values to lowercase.
      || (sample.quality !== "good" && sample.quality !== "Good")) {
    return false;
  }
  const actual = sample.value;
  if (typeof actual === "number" && typeof expectedValue === "number") {
    if (!Number.isFinite(actual) || !Number.isFinite(expectedValue)) return false;
    return Math.abs(actual - expectedValue) <= Math.max(1e-6, Math.abs(expectedValue) * 1e-6);
  }
  return Object.is(actual, expectedValue);
}
