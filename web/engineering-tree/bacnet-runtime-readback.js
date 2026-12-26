export function bacnetRuntimeReadbackErrorIsRetryable(error) {
  if (error?.name === "AbortError") return false;
  // Authentication/authorization and other client errors need user action;
  // transport failures and server-side errors may clear before the readback deadline.
  return !Number.isInteger(error?.status) || error.status >= 500;
}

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

export function bacnetRuntimeSnapshotCanReplace(current, incoming) {
  if (!incoming || !Array.isArray(incoming.points)
      || !Number.isSafeInteger(incoming.generation)) return false;
  const incomingById = new Map();
  for (const point of incoming.points) {
    if (!point || typeof point.point_id !== "string" || !point.point_id
        || incomingById.has(point.point_id)) return false;
    incomingById.set(point.point_id, point);
    if (point.value !== null && point.value !== undefined
        && (typeof point.value !== "object"
          || point.value.generation !== incoming.generation
          || !Number.isSafeInteger(point.value.sequence))) return false;
  }
  if (!current) return true;
  if (!Array.isArray(current.points) || !Number.isSafeInteger(current.generation)) return true;
  for (const revision of ["application_revision", "station_revision"]) {
    const previous = current[revision];
    const next = incoming[revision];
    if (Number.isSafeInteger(previous) && Number.isSafeInteger(next) && next < previous) {
      return false;
    }
  }
  if (incoming.generation < current.generation) return false;
  if (incoming.generation > current.generation) return true;

  const nextById = incomingById;
  for (const previous of current.points) {
    if (!previous?.value) continue;
    const next = nextById.get(previous.point_id);
    if (!next) {
      if (incoming.station_revision === current.station_revision
          && incoming.application_revision === current.application_revision) return false;
      continue;
    }
    if (!next.value) return false;
    if (previous.value.generation === current.generation
        && Number.isSafeInteger(previous.value.sequence)) {
      if (next.value.sequence < previous.value.sequence) return false;
      if (next.value.sequence === previous.value.sequence
          && JSON.stringify(next.value) !== JSON.stringify(previous.value)) return false;
    }
  }
  return true;
}
