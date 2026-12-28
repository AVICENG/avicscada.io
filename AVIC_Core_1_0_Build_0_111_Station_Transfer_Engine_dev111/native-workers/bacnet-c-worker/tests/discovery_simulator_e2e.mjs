import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";

const [workerPath, simulatorPath, interfaceName] = process.argv.slice(2);
if (!workerPath || !simulatorPath || !interfaceName) {
  throw new Error("usage: node discovery_simulator_e2e.mjs <worker> <server-simulator> <interface>");
}

const delay = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const installationId = "install-bacnet-simulator";
const projectId = "project-bacnet-simulator";
const stationId = "station-bacnet-simulator";
const driverInstanceId = "driver-bacnet-simulator";
const workerId = "11111111-1111-4111-8111-111111111111";
let frameBuffer = Buffer.alloc(0);
const pending = new Map();

function mergeLearnPageMetadata(aggregate,page) {
  const deviceKeys = [
    "read_property_multiple_supported",
    "segmentation_transmit_supported",
    "remote_max_apdu",
    "local_max_apdu",
    "negotiated_max_apdu",
    "rpm_plan_mode"
  ];
  const pageKeys = [
    "rpm_initial_group_size",
    "object_name_strategy",
    "learn_properties_strategy"
  ];
  for (const key of deviceKeys) {
    if (aggregate[key] !== page[key]) {
      throw new Error("BACnet device capability changed between Learn pages: " + key);
    }
  }
  for (const key of pageKeys) {
    if (aggregate[key] !== page[key]) aggregate[key] = "mixed";
  }
}

function verifyLearnPageMetadataMerge() {
  const capabilities = {
    read_property_multiple_supported: true,
    segmentation_transmit_supported: true,
    remote_max_apdu: 1476,
    local_max_apdu: 1476,
    negotiated_max_apdu: 1476
  };
  const first = {
    ...capabilities,
    rpm_initial_group_size: 29,
    rpm_plan_mode: "segmented_response_single_then_grouped",
    object_name_strategy: "rpm_single_unsegmented",
    learn_properties_strategy: "rpm_single_unsegmented"
  };
  const second = {
    ...capabilities,
    rpm_initial_group_size: 8,
    rpm_plan_mode: "segmented_response_single_then_grouped",
    object_name_strategy: "rpm_apdu_groups",
    learn_properties_strategy: "rpm_apdu_groups"
  };
  const final = {
    ...capabilities,
    rpm_initial_group_size: 3,
    rpm_plan_mode: "segmented_response_single_then_grouped",
    object_name_strategy: "rpm_single_unsegmented",
    learn_properties_strategy: "rpm_single_unsegmented"
  };
  const aggregate = { ...first };
  mergeLearnPageMetadata(aggregate,second);
  mergeLearnPageMetadata(aggregate,final);
  for (const key of [
    "rpm_initial_group_size",
    "object_name_strategy",
    "learn_properties_strategy"
  ]) {
    if (aggregate[key] !== "mixed") {
      throw new Error("Learn page-local metadata was not merged as mixed: " + key);
    }
  }
  if (aggregate.rpm_plan_mode !== "segmented_response_single_then_grouped") {
    throw new Error("Device-level RPM plan must remain stable across Learn pages");
  }
  let rejectedCapabilityChange = false;
  try {
    mergeLearnPageMetadata(aggregate,{ ...capabilities, negotiated_max_apdu: 480 });
  } catch {
    rejectedCapabilityChange = true;
  }
  if (!rejectedCapabilityChange) {
    throw new Error("Learn metadata merge accepted a changed device capability");
  }
}
verifyLearnPageMetadataMerge();

const simulator = spawn(simulatorPath, ["123"], {
  env: {
    ...process.env,
    BACNET_IFACE: interfaceName,
    BACNET_IP_PORT: "47808",
    // I-Have replies are broadcast to the Worker's bound BACnet/IP port.
    // Keep this aligned with local_port in the Worker CONFIGURE payload below.
    BACNET_IP_BROADCAST_PORT: "47809"
  },
  stdio: ["ignore", "ignore", "pipe"]
});

let simulatorError = "";
simulator.stderr.setEncoding("utf8");
simulator.stderr.on("data", (chunk) => { simulatorError += chunk; });

await delay(1000);
if (simulator.exitCode !== null) {
  throw new Error("Pinned BACnet/IP simulator exited during startup: " + simulatorError);
}

const worker = spawn(workerPath, [], {
  env: { ...process.env, BACNET_IFACE: interfaceName },
  stdio: ["pipe", "pipe", "inherit"]
});

worker.stdout.on("data", (chunk) => {
  frameBuffer = Buffer.concat([frameBuffer, chunk]);
  while (frameBuffer.length >= 4) {
    const length = frameBuffer.readUInt32BE(0);
    if (length === 0 || length > 1024 * 1024) {
      for (const waiter of pending.values()) waiter.reject(new Error("Invalid Worker IPC frame length"));
      pending.clear();
      frameBuffer = Buffer.alloc(0);
      return;
    }
    if (frameBuffer.length < length + 4) return;
    const frame = frameBuffer.subarray(4, length + 4);
    frameBuffer = frameBuffer.subarray(length + 4);
    let message;
    try {
      message = JSON.parse(frame.toString("utf8"));
    } catch (error) {
      for (const waiter of pending.values()) waiter.reject(error);
      pending.clear();
      return;
    }
    const waiter = pending.get(message.correlation_id);
    if (waiter) {
      pending.delete(message.correlation_id);
      waiter.resolve(message);
    }
  }
});

worker.on("exit", (code, signal) => {
  for (const waiter of pending.values()) {
    waiter.reject(new Error("BACnet Worker exited before replying to " + waiter.kind
      + " (code=" + code + ", signal=" + signal + ")"));
  }
  pending.clear();
});

let nextWorkerSequence = 1;
async function request(kind, payload, _sequence, timeoutMs = 5000) {
  const sequence = nextWorkerSequence++;
  const messageId = randomUUID();
  const message = {
    contract: "avic.driver.ipc",
    version: 1,
    message_id: messageId,
    kind,
    installation_id: installationId,
    project_id: projectId,
    station_id: stationId,
    driver_instance_id: driverInstanceId,
    worker_id: workerId,
    generation: 1,
    sequence,
    sent_at: new Date().toISOString(),
    correlation_id: null,
    payload
  };
  const responsePromise = new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      pending.delete(messageId);
      reject(new Error("Timed out waiting for Worker response to " + kind));
    }, timeoutMs);
    pending.set(messageId, {
      kind,
      resolve: (response) => { clearTimeout(timer); resolve(response); },
      reject: (error) => { clearTimeout(timer); reject(error); }
    });
  });
  const body = Buffer.from(JSON.stringify(message), "utf8");
  const header = Buffer.alloc(4);
  header.writeUInt32BE(body.length, 0);
  worker.stdin.write(Buffer.concat([header, body]));
  return responsePromise;
}

let workerStopped = false;
try {
  let response = await request("initialize", {
    handshake_version: 1,
    driver_id: "bacnet-ip"
  }, 1);
  if (response.kind !== "ready") throw new Error("Worker READY handshake failed: " + response.kind);

  // Negative routerEntryLifetime is a configuration error, not a request
  // to disable expiry or silently fall back to the default.
  response = await request("configure", {
    protocol: "bacnet-ip",
    host: "127.0.0.1",
    port: 47808,
    local_port: 47809,
    network_number: 1,
    device_instance: 4194302,
    timeout_ms: 10000,
    router_entry_lifetime_ms: -1
  }, 2);
  if (response.kind !== "error"
      || response.payload?.code !== "BACNET_ROUTER_LIFETIME_INVALID") {
    throw new Error("Worker did not fail closed on negative router_entry_lifetime_ms: "
      + JSON.stringify(response));
  }

  response = await request("configure", {
    protocol: "bacnet-ip",
    host: "127.0.0.1",
    port: 47808,
    local_port: 47809,
    network_number: 1,
    device_instance: 4194302,
    timeout_ms: 10000,
    // Niagara clamps configured routerEntryLifetime values to five minutes.
    router_entry_lifetime_ms: 1
  }, 2);
  if (response.kind !== "configured") throw new Error("Worker rejected BACnet simulator config: " + response.kind);
  if (response.payload?.router_entry_lifetime_ms !== 300000) {
    throw new Error("Worker did not apply Niagara's five-minute routerEntryLifetime minimum: "
      + JSON.stringify(response.payload));
  }

  response = await request("start", {}, 3);
  if (response.kind !== "status") throw new Error("Worker failed to start BACnet/IP datalink: " + response.kind);

  // Device Manager commands are privileged mutations. Exercise their complete
  // input allowlists and fail-closed validation before Discovery has populated
  // any remote device entries; these cases must not emit a BACnet APDU.
  async function expectWorkerError(kind, payload, expectedCode, label) {
    const result = await request(kind, payload, nextWorkerSequence);
    if (!result.kind.endsWith("_error")
        || result.payload?.code !== expectedCode) {
      throw new Error("Device Manager accepted invalid " + label + ": "
        + JSON.stringify(result));
    }
  }

  await expectWorkerError("time_synchronize",
    { mode: "local", scope: "local_network_ports", extra: true },
    "INVALID_TIME_SYNCHRONIZATION", "TimeSynchronization extra field");
  await expectWorkerError("time_synchronize",
    { mode: "device", scope: "local_network_ports" },
    "INVALID_TIME_SYNCHRONIZATION", "TimeSynchronization mode");
  await expectWorkerError("time_synchronize",
    { mode: "utc", scope: "all_networks" },
    "INVALID_TIME_SYNCHRONIZATION", "TimeSynchronization scope");

  await expectWorkerError("change_device_ids",
    { current_device_instances: [], new_device_instances: [], timeout_ms: 5000 },
    "INVALID_CHANGE_DEVICE_ID_BATCH", "empty Change Device ID batch");
  await expectWorkerError("change_device_ids",
    { current_device_instances: [123], new_device_instances: [123], timeout_ms: 5000 },
    "UNCHANGED_DEVICE_INSTANCE", "unchanged Device Instance");
  await expectWorkerError("change_device_ids",
    { current_device_instances: [4194302], new_device_instances: [123], timeout_ms: 5000 },
    "LOCAL_DEVICE_ID_CHANGE_FORBIDDEN", "local Worker Device Instance");
  await expectWorkerError("change_device_ids",
    { current_device_instances: [123], new_device_instances: [124], timeout_ms: 4999 },
    "INVALID_CHANGE_DEVICE_IDS", "non-Niagara Change Device ID timeout");
  console.log("Niagara Device Manager command validation: PASS "
    + "(TimeSynchronization allowlist/mode/scope and Change Device ID batch/local-ID/timeout gates)");

  response = await request("discover", {
    low_device_instance: 123,
    high_device_instance: 123,
    timeout_ms: 5000,
    max_devices: 16
  }, 4, 12000);
  if (response.kind !== "discover_result") {
    throw new Error("Worker did not return a correlated Discovery result: " + response.kind);
  }

  const observations = response.payload?.observations;
  if (!Array.isArray(observations)) throw new Error("Discovery result has no observations array");
  const devices = response.payload?.devices;
  if (!Array.isArray(devices)) throw new Error("Discovery result has no Device Manager records");
  const discovered = devices.find((item) => item.device_instance === 123);
  if (!discovered || !discovered.properties || typeof discovered.properties !== "object") {
    throw new Error("Device Manager result has no Niagara ReadProperty enrichment object");
  }
  const candidate = observations.find((item) =>
    item.source_driver_id === driverInstanceId
    && item.protocol === "bacnet"
    && typeof item.protocol_address === "string"
    && item.protocol_address.includes("/device-instance/123")
    && Array.isArray(item.identity_evidence)
    && item.identity_evidence.some((evidence) => evidence.field === "vendor_identifier")
    && item.identity_evidence.some((evidence) => evidence.field === "object_name")
  );
  if (!candidate) {
    throw new Error("Pinned simulator I-Am did not become a BACnet Discovery observation");
  }

  response = await request("who_has", {
    object_identifier: { object_type: 0, object_instance: 1000 },
    object_name: null,
    low_device_instance: 123,
    high_device_instance: 123,
    response_window_ms: 1500
  }, 5, 7000);
  if (response.kind !== "who_has_result"
      || !Array.isArray(response.payload?.results)
      || response.payload?.truncated !== false
      || response.payload?.response_window_ms !== 1500) {
    throw new Error("Niagara Who-Has did not return a bounded I-Have response collection: "
      + JSON.stringify(response));
  }
  const whoHasMatch = response.payload.results.find((item) =>
    item.device_instance === 123
    && item.object_type === 0
    && item.object_instance === 1000
    && typeof item.object_name === "string"
    && item.object_name.length > 0
    && item.source_mac_length === 6
    && typeof item.source_mac_hex === "string"
    && typeof item.source_address === "string"
    && /^\d+\.\d+\.\d+\.\d+:\d+$/.test(item.source_address)
  );
  if (!whoHasMatch) {
    throw new Error("Who-Has did not correlate the simulator I-Have with Device/Object identity and source address");
  }

  // BACnet Device Instance is a 22-bit inclusive range. Niagara accepts
  // 4,194,303 as both the lower and upper Who-Has device bound.
  response = await request("who_has", {
    object_identifier: { object_type: 0, object_instance: 1000 },
    object_name: null,
    low_device_instance: 4194303,
    high_device_instance: 4194303,
    response_window_ms: 100
  }, 6, 3000);
  if (response.kind !== "who_has_result"
      || !Array.isArray(response.payload?.results)
      || response.payload?.results.length !== 0
      || response.payload?.truncated !== false) {
    throw new Error("Niagara Who-Has rejected the inclusive maximum Device Instance bound: "
      + JSON.stringify(response));
  }

  response = await request("who_has", {
    object_identifier: { object_type: 0, object_instance: 1000 },
    object_name: null,
    low_device_instance: 4194304,
    high_device_instance: 4194304,
    response_window_ms: 100
  }, 7, 3000);
  if (response.kind !== "who_has_error"
      || response.payload?.code !== "INVALID_WHO_HAS") {
    throw new Error("Who-Has accepted a Device Instance above the 22-bit maximum: "
      + JSON.stringify(response));
  }

  const expectedObjectCount = discovered.properties.object_list_count?.value;
  if (!Number.isInteger(expectedObjectCount) || expectedObjectCount < 100) {
    throw new Error("120-object Learn fixture did not expose at least 100 Object_List entries");
  }
  const learnPageSize = 40;
  const learnedObjects = [];
  const learnedNames = [];
  const learnedProperties = [];
  let learnMetadata = null;
  let segmentedAckReassembledCount = 0;
  let learnOffset = 0;
  let learnPages = 0;
  do {
    response = await request("enumerate_point_objects", {
      device_instance: 123,
      timeout_ms: 10000,
      offset: learnOffset,
      limit: learnPageSize
    }, learnPages, 12000);
    if (response.kind !== "point_object_enumeration_result") {
      throw new Error("Niagara Object_List page failed at offset " + learnOffset + ": "
        + JSON.stringify(response.payload));
    }
    const page = response.payload;
    const recognizedStrategies = [
      "rpm_single_segmented",
      "rpm_single_unsegmented",
      "rpm_apdu_groups",
      "rpm_groups_with_individual_fallback",
      "individual_read_property"
    ];
    if (!recognizedStrategies.includes(page?.object_name_strategy)
        || !recognizedStrategies.includes(page?.learn_properties_strategy)) {
      throw new Error("Object_List page exposed an unrecognized per-page ReadProperty strategy");
    }
    const pageObjects = page?.objects;
    const pageNames = page?.object_names;
    const pageProperties = page?.object_properties;
    const pageCount = page?.page_count;
    const nextOffset = page?.next_offset;
    const hasMore = page?.has_more;
    if (page?.stage !== "object_list"
        || page?.complete !== true
        || page?.device_instance !== 123
        || page?.offset !== learnOffset
        || !Number.isInteger(page?.object_count)
        || page.object_count !== expectedObjectCount
        || !Number.isInteger(pageCount)
        || !Array.isArray(pageObjects)
        || pageObjects.length !== pageCount
        || pageObjects.length < 1
        || pageObjects.length > learnPageSize
        || !Array.isArray(pageNames)
        || pageNames.length > learnPageSize
        || !Array.isArray(pageProperties)
        || pageProperties.length > learnPageSize * 2
        || nextOffset !== learnOffset + pageObjects.length
        || hasMore !== (nextOffset < expectedObjectCount)
        || pageObjects.some((item, index) => item?.array_index !== learnOffset + index + 1)) {
      throw new Error("Object_List page metadata or index continuity is invalid at offset "
        + learnOffset);
    }
    if (!Number.isInteger(page?.segmented_ack_reassembled_count)
        || page.segmented_ack_reassembled_count < 0) {
      throw new Error("Segmented ComplexACK reassembly diagnostic is missing or invalid");
    }
    segmentedAckReassembledCount = Math.max(
      segmentedAckReassembledCount, page.segmented_ack_reassembled_count);
    if (!learnMetadata) {
      learnMetadata = page;
    } else {
      mergeLearnPageMetadata(learnMetadata,page);
    }
    learnedObjects.push(...pageObjects);
    learnedNames.push(...pageNames);
    learnedProperties.push(...pageProperties);
    learnOffset = nextOffset;
    learnPages += 1;
    if (learnPages > Math.ceil(expectedObjectCount / learnPageSize)) {
      throw new Error("Object_List pagination exceeded the bounded page count");
    }
    if (!hasMore) break;
  } while (true);
  if (learnOffset !== expectedObjectCount || learnedObjects.length !== expectedObjectCount
      || learnPages < 3) {
    throw new Error("Object_List paging did not assemble the complete 100+ object inventory in at least three pages");
  }
  response = {
    kind: "point_object_enumeration_result",
    payload: {
      ...learnMetadata,
      objects: learnedObjects,
      object_names: learnedNames,
      object_properties: learnedProperties,
      has_more: false,
      next_offset: learnOffset,
      page_count: learnPages
    }
  };
  const pointObjects = response.payload.objects;
  if (response.payload?.stage !== "object_list"
      || response.payload?.complete !== true
      || response.payload?.object_count !== expectedObjectCount
      || !Array.isArray(pointObjects)
      || pointObjects.length !== expectedObjectCount
      || !pointObjects.some((item) => item.object_type === 8 && item.object_instance === 123)) {
    throw new Error("Object_List enumeration did not return the complete indexed object inventory");
  }
  const objectNames = response.payload?.object_names;
  const objectNamesAligned = Array.isArray(objectNames)
    && objectNames.length === pointObjects.length
    && objectNames.every((item) => {
      const object = pointObjects.find(candidate =>
        candidate.object_type === item?.object?.object_type
        && candidate.object_instance === item?.object?.object_instance);
      return object !== undefined
        && item?.property_id === 77
        && item?.array_index === 4294967295;
    });
  if (!objectNamesAligned
      || !objectNames.some((item) => item?.object?.object_type === 8
        && item?.object?.object_instance === 123
        && item?.status === "success"
        && typeof item?.typed_value?.value === "string")) {
    throw new Error("Niagara Object_Name phase did not return the Device object name");
  }

  const objectNameForInstance = (instance) => objectNames.find((item) =>
    item?.object?.object_type === 0 && item?.object?.object_instance === instance
  )?.typed_value?.value;
  const firstShortName = objectNameForInstance(1000);
  const middleLongName = objectNameForInstance(1040);
  const finalShortName = objectNameForInstance(1080);
  if (typeof firstShortName !== "string"
      || typeof middleLongName !== "string"
      || typeof finalShortName !== "string"
      || firstShortName.length >= middleLongName.length
      || finalShortName.length >= middleLongName.length) {
    throw new Error("Simulator did not preserve short/long/short Object_Name payloads across Learn pages");
  }

  response = await request("who_has", {
    object_identifier: null,
    object_name: firstShortName,
    low_device_instance: 123,
    high_device_instance: 123,
    response_window_ms: 1500
  }, 6, 7000);
  if (response.kind !== "who_has_result"
      || !response.payload?.results?.some((item) =>
        item.device_instance === 123
        && item.object_type === 0
        && item.object_instance === 1000
        && item.object_name === firstShortName)) {
    throw new Error("Name-based Niagara Who-Has did not correlate the I-Have response");
  }
  // The preceding request is name-based Who-Has; required Learn properties
  // belong to the paged Object_List result, not to the Who-Has response.
  const objectProperties = learnedProperties;
  const propertyObjectPositions = Array.isArray(objectProperties)
    ? objectProperties.map((item) => pointObjects.findIndex((object) =>
      object.object_type === item?.object?.object_type
      && object.object_instance === item?.object?.object_instance))
    : [];
  const requiredPropertiesAligned = Array.isArray(objectProperties)
    && objectProperties.length > pointObjects.length
    && objectProperties.every((item) =>
      Number.isInteger(item?.property_id)
      && item?.array_index === 4294967295
      && Number.isInteger(item?.object?.object_type)
      && Number.isInteger(item?.object?.object_instance))
    && propertyObjectPositions.every((position, index) =>
      position >= 0 && (index === 0 || position >= propertyObjectPositions[index - 1]));
  if (!requiredPropertiesAligned
      || !objectProperties.some((item) => item?.object?.object_type === 8
        && item?.object?.object_instance === 123
        && item?.property_id === 28
        && item?.status === "success"
        && typeof item?.typed_value?.value === "string")) {
    throw new Error("Niagara getDiscoveryPropIds mapping did not return the Device Description property");
  }
  // response now contains the subsequent Who-Has exchange. RPM strategy
  // belongs to the aggregated paged Learn metadata, not to that unrelated
  // response; preserve the actual transport diagnostics from all pages.
  const rpmNegotiation = learnMetadata;
  // The pinned Niagara Learn fixture uses short/long/short Object_Name
  // payloads across consecutive pages. The two actual per-page negotiation
  // strategies must aggregate as mixed. rpm_plan_mode is different: it is
  // calculated once from device RPM/segmentation/APDU capability before the
  // page reads, so it must remain a concrete plan mode, never "mixed".
  if (process.env.AVIC_BACNET_EXPECT_NO_RPM !== "1"
      && process.env.AVIC_BACNET_EXPECT_RPM_GROUP_FALLBACK !== "1"
      && process.env.AVIC_BACNET_EXPECT_RPM_INDIVIDUAL_FALLBACK !== "1") {
    for (const strategy of ["object_name_strategy", "learn_properties_strategy"]) {
      if (rpmNegotiation?.[strategy] !== "mixed") {
        throw new Error("Baseline mixed-name Niagara Learn fixture must aggregate page-local "
          + strategy + " as mixed: " + String(rpmNegotiation?.[strategy]));
      }
    }
    if (!["grouped", "segmented_response_single_then_grouped",
      "individual_read_property"].includes(rpmNegotiation?.rpm_plan_mode)) {
      throw new Error("Niagara Learn must retain its concrete device-level RPM plan mode: "
        + String(rpmNegotiation?.rpm_plan_mode));
    }
  }
  if (rpmNegotiation?.object_name_strategy !== "mixed"
      && rpmNegotiation?.object_name_strategy !== "rpm_single_segmented"
      && rpmNegotiation?.object_name_strategy !== "rpm_single_unsegmented"
      && rpmNegotiation?.object_name_strategy !== "rpm_apdu_groups"
      && rpmNegotiation?.object_name_strategy !== "rpm_groups_with_individual_fallback"
      && rpmNegotiation?.object_name_strategy !== "individual_read_property") {
    throw new Error("Niagara Object_Name phase did not expose a recognized transport strategy");
  }
  if (rpmNegotiation?.learn_properties_strategy !== "mixed"
      && rpmNegotiation?.learn_properties_strategy !== "rpm_single_segmented"
      && rpmNegotiation?.learn_properties_strategy !== "rpm_single_unsegmented"
      && rpmNegotiation?.learn_properties_strategy !== "rpm_apdu_groups"
      && rpmNegotiation?.learn_properties_strategy !== "rpm_groups_with_individual_fallback"
      && rpmNegotiation?.learn_properties_strategy !== "individual_read_property") {
    throw new Error("Niagara normal Learn phase did not expose a recognized transport strategy");
  }
  const noRpmScenario = process.env.AVIC_BACNET_EXPECT_NO_RPM === "1";
  const groupFallbackScenario = process.env.AVIC_BACNET_EXPECT_RPM_GROUP_FALLBACK === "1";
  const individualFallbackScenario = process.env.AVIC_BACNET_EXPECT_RPM_INDIVIDUAL_FALLBACK === "1";
  const matchesPageStrategy = (actual,expected) =>
    actual === expected || actual === "mixed";
  // Niagara Learn may enumerate non-point BACnet objects whose type-specific
  // discovery properties are unsupported. Candidate point rows require a
  // successful primary value, so assert that for the 120 Analog Input and
  // 120 Analog Output objects deliberately added by this simulator fixture.
  const learnFixturePointObjects = pointObjects.filter((object) =>
    (object.object_type === 0 || object.object_type === 1)
    && object.object_instance >= 1000 && object.object_instance < 1120);
  const missingLearnFixturePoints = learnFixturePointObjects.filter((object) =>
    !objectProperties.some((item) =>
      item?.object?.object_type === object.object_type
      && item?.object?.object_instance === object.object_instance
      && item?.property_id === 85
      && item?.status === "success" && item?.typed_value));
  const learnFixturePointCoverageComplete =
    learnFixturePointObjects.length === 240 && missingLearnFixturePoints.length === 0;
  if (noRpmScenario) {
    if (rpmNegotiation?.read_property_multiple_supported !== false
        || rpmNegotiation?.object_name_strategy !== "individual_read_property"
        || rpmNegotiation?.learn_properties_strategy !== "individual_read_property"
        || objectNames.length !== pointObjects.length
        || objectProperties.length !== pointObjects.length * 2
        || objectNames.some((item) => item?.status !== "success" || !item?.typed_value)
        || objectProperties.some((item) =>
          !["success", "read_error"].includes(item?.status)
          || (item?.status === "success" && !item?.typed_value))
        || !learnFixturePointCoverageComplete) {
      throw new Error("RPM-disabled Learn did not complete through individual ReadProperty: "
        + JSON.stringify({
          readMultiple: rpmNegotiation?.read_property_multiple_supported,
          nameStrategy: rpmNegotiation?.object_name_strategy,
          propertyStrategy: rpmNegotiation?.learn_properties_strategy,
          objectCount: pointObjects.length,
          names: objectNames.length,
          properties: objectProperties.length,
          propertyStatuses: objectProperties.reduce((counts, item) => {
            counts[item?.status || "missing"] = (counts[item?.status || "missing"] || 0) + 1;
            return counts;
          }, {}),
          missingSuccessfulObjectSample: pointObjects.filter((object) =>
            !objectProperties.some((item) =>
              item?.object?.object_type === object.object_type
              && item?.object?.object_instance === object.object_instance
              && item?.property_id !== 28
              && item?.status === "success" && item?.typed_value))
            .slice(0, 12).map((object) => ({
              type: object.object_type, instance: object.object_instance
            }))
        }));
    }
    console.log("Niagara Learn without RPM: PASS ("
      + pointObjects.length + " objects; Object_Name and required properties via individual ReadProperty)");
  } else if (groupFallbackScenario) {
    if (rpmNegotiation?.read_property_multiple_supported !== true
        || !matchesPageStrategy(rpmNegotiation?.object_name_strategy,"rpm_apdu_groups")
        || !matchesPageStrategy(rpmNegotiation?.learn_properties_strategy,"rpm_apdu_groups")
        || objectNames.length !== pointObjects.length
        || objectProperties.length !== pointObjects.length * 2
        || objectNames.some((item) => item?.status !== "success" || !item?.typed_value)
        || objectProperties.some((item) =>
          !["success", "read_error"].includes(item?.status)
          || (item?.status === "success" && !item?.typed_value))
        || !learnFixturePointCoverageComplete) {
      const countStatuses = (items) => items.reduce((counts, item) => {
        const status = item?.status || "missing";
        counts[status] = (counts[status] || 0) + 1;
        return counts;
      }, {});
      const missingNames = pointObjects.filter((object) =>
        !objectNames.some((item) => item?.object?.object_type === object.object_type
          && item?.object?.object_instance === object.object_instance
          && item?.status === "success" && item?.typed_value))
        .slice(0, 10).map((object) => ({
          type: object.object_type, instance: object.object_instance
        }));
      const missingProperties = pointObjects.filter((object) =>
        !objectProperties.some((item) => item?.object?.object_type === object.object_type
          && item?.object?.object_instance === object.object_instance
          && item?.property_id === 85 && item?.status === "success" && item?.typed_value))
        .slice(0, 10).map((object) => ({
          type: object.object_type, instance: object.object_instance
        }));
      const missingLearnFixturePoints = learnFixturePointObjects.filter((object) =>
        !objectProperties.some((item) =>
          item?.object?.object_type === object.object_type
          && item?.object?.object_instance === object.object_instance
          && item?.property_id === 85 && item?.status === "success" && item?.typed_value))
        .slice(0, 12).map((object) => ({
          type: object.object_type, instance: object.object_instance
        }));
      throw new Error("Adaptive RPM group fallback did not recover complete Learn data: "
        + JSON.stringify({
          metadata: {
            stage: rpmNegotiation?.stage,
            object_count: rpmNegotiation?.object_count,
            read_property_multiple_supported: rpmNegotiation?.read_property_multiple_supported,
            segmentation_transmit_supported: rpmNegotiation?.segmentation_transmit_supported,
            object_name_strategy: rpmNegotiation?.object_name_strategy,
            learn_properties_strategy: rpmNegotiation?.learn_properties_strategy,
            rpm_initial_group_size: rpmNegotiation?.rpm_initial_group_size
          },
          expectedNames: pointObjects.length,
          actualNames: objectNames.length,
          expectedProperties: pointObjects.length * 2,
          actualProperties: objectProperties.length,
          nameStatuses: countStatuses(objectNames),
          propertyStatuses: countStatuses(objectProperties),
          learnFixturePointCount: learnFixturePointObjects.length,
          missingLearnFixturePoints,
          missingNames,
          missingProperties
        }));
    }
    console.log("Niagara Learn adaptive RPM fallback: PASS (oversized groups rejected; halved groups completed; page-local strategies may aggregate as mixed)");
  } else if (individualFallbackScenario) {
    if (rpmNegotiation?.read_property_multiple_supported !== true
        || !matchesPageStrategy(rpmNegotiation?.object_name_strategy,"rpm_groups_with_individual_fallback")
        || !matchesPageStrategy(rpmNegotiation?.learn_properties_strategy,"rpm_groups_with_individual_fallback")
        || objectNames.length !== pointObjects.length
        || objectProperties.length !== pointObjects.length * 2
        || objectNames.some((item) => item?.status !== "success" || !item?.typed_value)
        || objectProperties.some((item) =>
          !["success", "read_error"].includes(item?.status)
          || (item?.status === "success" && !item?.typed_value))
        || !learnFixturePointCoverageComplete) {
      throw new Error("RPM failure did not fall back to complete individual ReadProperty Learn: "
        + JSON.stringify({ metadata: rpmNegotiation, names: objectNames.length,
          properties: objectProperties.length }));
    }
    console.log("Niagara Learn RPM failure fallback: PASS (RPM rejected at every group size; individual ReadProperty completed Learn)");
  } else {
    if (rpmNegotiation?.read_property_multiple_supported !== true
      || typeof rpmNegotiation?.segmentation_transmit_supported !== "boolean"
      || !Number.isInteger(rpmNegotiation?.remote_max_apdu)
      || rpmNegotiation.remote_max_apdu < 50
      || !Number.isInteger(rpmNegotiation?.local_max_apdu)
      || rpmNegotiation.local_max_apdu < 50
      || rpmNegotiation?.negotiated_max_apdu !== Math.min(
        rpmNegotiation.local_max_apdu, rpmNegotiation.remote_max_apdu)
      || !matchesPageStrategy(rpmNegotiation?.rpm_plan_mode,"segmented_response_single_then_grouped")
      || (rpmNegotiation?.rpm_initial_group_size !== "mixed"
        && rpmNegotiation?.rpm_initial_group_size !== Math.floor(
          rpmNegotiation.negotiated_max_apdu / 50))) {
    throw new Error("Niagara RPM capability or APDU/segmentation negotiation data is missing");
    }
  }

  if (!noRpmScenario && !groupFallbackScenario && !individualFallbackScenario) {
  const selectedPoint = pointObjects.find((object) => object.object_type === 0)
    ?? pointObjects.find((object) => object.object_type !== 8
      && object.object_type !== 20 && object.object_type !== 27);
  if (!selectedPoint) throw new Error("Simulator Object_List has no non-Device point object");
  response = await request("discover_point_properties", {
    device_instance: 123,
    object_type: selectedPoint.object_type,
    object_instance: selectedPoint.object_instance,
    timeout_ms: 10000
  }, 6);
  const selectedProperties = response.payload?.properties;
  if (response.kind !== "point_property_discovery_result"
      || !Array.isArray(selectedProperties)
      || selectedProperties.length === 0
      || !selectedProperties.every((item) =>
        item?.object?.object_type === selectedPoint.object_type
        && item?.object?.object_instance === selectedPoint.object_instance
        && Number.isInteger(item?.property_id)
        && typeof item?.status === "string")) {
    throw new Error("Niagara selected-point Discover did not return valid property rows: "
      + JSON.stringify(response.payload));
  }
  if (response.payload?.strategy !== "rpm_all"
      && response.payload?.strategy !== "required_property_read_property_fallback"
      && response.payload?.strategy !== "required_property_read_property") {
    throw new Error("Niagara selected-point Discover did not expose a recognized strategy");
  }
  if (selectedProperties.some((item) => item?.property_id === 8)) {
    throw new Error("Niagara selected-point Discover leaked the synthetic PROP_ALL row");
  }
  const selectedPointStrategy = response.payload?.strategy;

  const arrayPoint = pointObjects.find((object) => object.object_type === 1);
  if (!arrayPoint) {
    throw new Error("Simulator fixture has no Analog Output for Priority_Array expansion");
  }
  response = await request("discover_point_array_elements", {
    device_instance: 123,
    object_type: arrayPoint.object_type,
    object_instance: arrayPoint.object_instance,
    property_id: 87,
    timeout_ms: 10000
  }, 6, 12000);
  const arrayElements = response.payload?.elements;
  if (response.kind !== "point_array_elements_result"
      || response.payload?.property_id !== 87
      || response.payload?.element_count !== 16
      || !Array.isArray(arrayElements)
      || arrayElements.length !== 16
      || arrayElements.some((item, index) =>
        item?.array_index !== index + 1
        || item?.status !== "success"
        || !item?.typed_value)) {
    throw new Error("Niagara ARRAY -> ELEMENT expansion failed for Priority_Array: "
      + JSON.stringify(response.payload));
  }
  console.log("Niagara ARRAY -> ELEMENT: PASS (Priority_Array index 0 length=16; indexes 1..16 typed)");

  // Exercise the real outbound client path against the simulator's writable
  // Analog Output, then require a fresh remote ReadProperty readback.
  response = await request("write_point", {
    command_id: "simulator-write-ao-1000",
    reservation_sequence: 1,
    device_instance: 123,
    object_type: arrayPoint.object_type,
    object_instance: arrayPoint.object_instance,
    property_id: 85,
    array_index: 4294967295,
    priority: 8,
    value: { kind: "real", value: 27.5 },
    timeout_ms: 10000
  }, 7, 12000);
  const writeReadback = response.payload?.readback;
  const writePrioritySlot = response.payload?.priority_slot;
  if (response.kind !== "write_result"
      || response.payload?.command_id !== "simulator-write-ao-1000"
      || response.payload?.reservation_sequence !== 1
      || response.payload?.device_instance !== 123
      || response.payload?.object_type !== arrayPoint.object_type
      || response.payload?.object_instance !== arrayPoint.object_instance
      || response.payload?.property_id !== 85
      || response.payload?.priority !== 8
      || response.payload?.acknowledged !== true
      || !Number.isInteger(response.payload?.readback_sequence)
      || response.payload.readback_sequence <= 0
      || !Number.isInteger(response.payload?.readback_observed_at_ns)
      || response.payload.readback_observed_at_ns <= 0
      || writeReadback?.value_type !== "real"
      || Math.abs(Number(writeReadback?.value) - 27.5) > 0.001
      || writePrioritySlot?.value_type !== "real"
      || Math.abs(Number(writePrioritySlot?.value) - 27.5) > 0.001
      || !["ingress_admitted", "disabled", "unmapped"].includes(
        response.payload?.telemetry_delivery)) {
    throw new Error("BACnet WriteProperty ACK + remote Present_Value readback failed: "
      + JSON.stringify(response));
  }
  console.log("BACnet client WriteProperty: PASS (ACK + selected Priority_Array slot + Present_Value readback)");

  // A lower-priority write must be confirmed by its own slot even while a
  // higher-priority slot keeps Present_Value unchanged.
  response = await request("write_point", {
    command_id: "simulator-write-ao-1000-priority-12",
    reservation_sequence: 2,
    device_instance: 123,
    object_type: arrayPoint.object_type,
    object_instance: arrayPoint.object_instance,
    property_id: 85,
    array_index: 4294967295,
    priority: 12,
    value: { kind: "real", value: 19.0 },
    timeout_ms: 10000
  }, 8, 12000);
  const lowerPrioritySlot = response.payload?.priority_slot;
  const overriddenPresentValue = response.payload?.readback;
  if (response.kind !== "write_result"
      || response.payload?.acknowledged !== true
      || lowerPrioritySlot?.value_type !== "real"
      || Math.abs(Number(lowerPrioritySlot?.value) - 19.0) > 0.001
      || overriddenPresentValue?.value_type !== "real"
      || Math.abs(Number(overriddenPresentValue?.value) - 27.5) > 0.001) {
    throw new Error("Lower-priority slot write was not independently verified under a higher-priority Present_Value: "
      + JSON.stringify(response));
  }
  console.log("BACnet Priority_Array authority: PASS (priority 12 slot=19.0 while Present_Value remains 27.5 from priority 8)");

  response = await request("write_point", {
    command_id: "simulator-relinquish-ao-1000-priority-8",
    reservation_sequence: 3,
    device_instance: 123,
    object_type: arrayPoint.object_type,
    object_instance: arrayPoint.object_instance,
    property_id: 85,
    array_index: 4294967295,
    priority: 8,
    value: { kind: "null", value: null },
    timeout_ms: 10000
  }, 9, 12000);
  const relinquishedSlot = response.payload?.priority_slot;
  const fallbackPresentValue = response.payload?.readback;
  if (response.kind !== "write_result"
      || response.payload?.acknowledged !== true
      || relinquishedSlot?.value_type !== "null"
      || relinquishedSlot?.value !== null
      || fallbackPresentValue?.value_type !== "real"
      || Math.abs(Number(fallbackPresentValue?.value) - 19.0) > 0.001) {
    throw new Error("BACnet NULL relinquish did not verify the selected slot and reveal the next priority: "
      + JSON.stringify(response));
  }
  console.log("BACnet Priority_Array relinquish: PASS (priority 8 NULL verified; Present_Value falls back to priority 12)");

  // Exercise the real Multi-State Value path. The Worker must read the live
  // Number_Of_States property before sending a non-NULL WriteProperty.
  const multiStatePoint = pointObjects.find((object) => object.object_type === 19);
  if (!multiStatePoint) {
    throw new Error("Simulator Object_List has no Multi-State Value for typed-write validation");
  }
  response = await request("read", {
    device_instance: 123,
    object_type: multiStatePoint.object_type,
    object_instance: multiStatePoint.object_instance,
    property_id: 74,
    array_index: 4294967295,
    timeout_ms: 10000
  }, 10, 12000);
  const numberOfStates = response.payload?.typed_value;
  const stateLimit = Number(numberOfStates?.value);
  if (response.kind !== "read_result"
      || numberOfStates?.value_type !== "unsigned"
      || !Number.isInteger(stateLimit)
      || stateLimit < 1) {
    throw new Error("Multi-State Value Number_Of_States could not be read as a positive unsigned property: "
      + JSON.stringify(response));
  }

  response = await request("write_point", {
    command_id: "simulator-write-msv-valid",
    reservation_sequence: 4,
    device_instance: 123,
    object_type: multiStatePoint.object_type,
    object_instance: multiStatePoint.object_instance,
    property_id: 85,
    array_index: 4294967295,
    priority: 8,
    value: { kind: "enumerated", value: 1 },
    timeout_ms: 10000
  }, 11, 12000);
  if (response.kind !== "write_result"
      || response.payload?.acknowledged !== true
      || response.payload?.priority_slot?.value_type !== "unsigned"
      || Number(response.payload?.priority_slot?.value) !== 1
      || response.payload?.readback?.value_type !== "unsigned"
      || Number(response.payload?.readback?.value) !== 1) {
    throw new Error("Valid Multi-State Value Present_Value write did not pass ACK and Priority_Array readback: "
      + JSON.stringify(response));
  }
  console.log("BACnet Multi-State Value write: PASS (state 1 within Number_Of_States="
    + String(stateLimit) + "; ACK + selected slot readback)");

  response = await request("write_point", {
    command_id: "simulator-write-msv-out-of-range",
    reservation_sequence: 5,
    device_instance: 123,
    object_type: multiStatePoint.object_type,
    object_instance: multiStatePoint.object_instance,
    property_id: 85,
    array_index: 4294967295,
    priority: 8,
    value: { kind: "enumerated", value: stateLimit + 1 },
    timeout_ms: 10000
  }, 12, 12000);
  if (response.kind !== "write_error"
      || response.payload?.code !== "MULTISTATE_PRESENT_VALUE_OUT_OF_RANGE") {
    throw new Error("Out-of-range Multi-State Value was not rejected before WriteProperty: "
      + JSON.stringify(response));
  }
  console.log("BACnet Multi-State range gate: PASS (state "
    + String(stateLimit + 1) + " rejected before WriteProperty)");

  const partialArrayPoint = pointObjects.find((object) =>
    object.object_type === 1 && object.object_instance === 1001);
  if (!partialArrayPoint) {
    throw new Error("Simulator fixture has no Analog Output reserved for partial-element failure");
  }
  response = await request("discover_point_array_elements", {
    device_instance: 123,
    object_type: partialArrayPoint.object_type,
    object_instance: partialArrayPoint.object_instance,
    property_id: 87,
    timeout_ms: 10000
  }, 6, 12000);
  const partialElements = response.payload?.elements;
  if (response.kind !== "point_array_elements_result"
      || response.payload?.element_count !== 16
      || !Array.isArray(partialElements)
      || partialElements.length !== 16
      || partialElements.some((item, index) =>
        item?.array_index !== index + 1
        || (index === 2
          ? item?.status !== "property_error" || item?.typed_value !== undefined
          : item?.status !== "success" || !item?.typed_value))) {
    throw new Error("Niagara ARRAY -> ELEMENT lost sibling rows after one inaccessible slot: "
      + JSON.stringify(response.payload));
  }
  console.log("Niagara ARRAY partial failure: PASS (index 3 isolated; other 15 elements retained)");

  response = await request("discover_point_facets", {
    device_instance: 123,
    object_type: selectedPoint.object_type,
    object_instance: selectedPoint.object_instance,
    timeout_ms: 10000
  }, 7);
  const facets = response.payload?.facets;
  const expectedFacetIds = selectedPoint.object_type === 0
    || selectedPoint.object_type === 1
    || selectedPoint.object_type === 2
    || selectedPoint.object_type === 45
    || selectedPoint.object_type === 46
    || selectedPoint.object_type === 48 ? [106, 69, 65, 117]
    : selectedPoint.object_type === 3
      || selectedPoint.object_type === 4
      || selectedPoint.object_type === 5 ? [4, 46]
      : selectedPoint.object_type === 13
        || selectedPoint.object_type === 14
        || selectedPoint.object_type === 19 ? [110] : [];
  if (response.kind !== "point_facets_result"
      || !Array.isArray(facets)
      || response.payload?.facet_property_count !== expectedFacetIds.length
      || !expectedFacetIds.every((propertyId) =>
        facets.some((facet) => facet?.property_id === propertyId))) {
    throw new Error("Niagara Discover Facets property map mismatch: "
      + JSON.stringify(response.payload));
  }
  if (facets.some((facet) => facet?.name === "precision")
      && !facets.some((facet) => facet?.source_property_id === 106)) {
    throw new Error("Derived Niagara precision facet has no Resolution source");
  }

  const priorityPoint = pointObjects.find((object) =>
    object.object_type === 2 || object.object_type === 5 || object.object_type === 19)
    ?? selectedPoint;
  const hasPriorityFacet = priorityPoint.object_type === 2
    || priorityPoint.object_type === 5 || priorityPoint.object_type === 19;
  response = await request("discover_point_facets", {
    device_instance: 123,
    object_type: priorityPoint.object_type,
    object_instance: priorityPoint.object_instance,
    timeout_ms: 10000
  }, 8);
  const priorityFacets = response.payload?.facets;
  const priorityFacet = Array.isArray(priorityFacets)
    ? priorityFacets.find((facet) => facet?.name === "priPV") : undefined;
  if (response.kind !== "point_facets_result"
      || (hasPriorityFacet && (!priorityFacet
        || priorityFacet.property_id !== 87
        || typeof priorityFacet.value !== "boolean"
        || typeof priorityFacet.read_succeeded !== "boolean"))
      || (!hasPriorityFacet && priorityFacet)) {
    throw new Error("Niagara priPV facet behavior mismatch: "
      + JSON.stringify(response.payload));
  }

  response = await request("check_point_priority_array", {
    device_instance: 123,
    object_type: priorityPoint.object_type,
    object_instance: priorityPoint.object_instance,
    timeout_ms: 10000
  }, 9);
  const priorityProbe = response.payload;
  const priorityProbeStateValid = priorityProbe?.supported === true
    ? priorityProbe.state === "present"
    : priorityProbe?.state === "absent"
      ? priorityProbe.error_class === 2 && priorityProbe.error_code === 32
      : priorityProbe?.state === "unknown";
  if (response.kind !== "point_priority_array_result"
      || priorityProbe?.property_id !== 87
      || typeof priorityProbe?.supported !== "boolean"
      || priorityProbe?.strategy !== "read_property_probe"
      || !priorityProbeStateValid
      || (hasPriorityFacet
        && priorityProbe.supported !== priorityFacet.value)) {
    throw new Error("Niagara Priority_Array probe contract mismatch: "
      + JSON.stringify(response.payload));
  }

  console.log("Niagara selected-point Discover: PASS ("
    + selectedProperties.length + " property rows, strategy="
    + selectedPointStrategy + ")");
  console.log("Niagara Discover Facets: PASS ("
    + expectedFacetIds.length + " type-mapped facet properties)");
  console.log("Niagara priPV / Check Priority Array: PASS (property 87 probe)");

  response = await request("read", {
    device_instance: 123,
    object_type: selectedPoint.object_type,
    object_instance: selectedPoint.object_instance,
    property_id: 85,
    array_index: 4294967295,
    timeout_ms: 10000
  }, 10);
  if (response.kind !== "read_result"
      || response.payload?.device_instance !== 123
      || response.payload?.object_type !== selectedPoint.object_type
      || response.payload?.object_instance !== selectedPoint.object_instance
      || response.payload?.property_id !== 85
      || response.payload?.array_index !== 4294967295
      || !Number.isInteger(response.payload?.application_data_length)
      || response.payload.application_data_length <= 0
      || !Number.isInteger(response.payload?.readback_sequence)
      || response.payload.readback_sequence <= 0
      || !Number.isInteger(response.payload?.readback_observed_at_ns)
      || response.payload.readback_observed_at_ns <= 0
      || !response.payload?.typed_value
      || typeof response.payload?.telemetry_delivery !== "string") {
    throw new Error("Niagara ProxyExt ReadProperty result mismatch: "
      + JSON.stringify(response));
  }
  console.log("Niagara ProxyExt ReadProperty: PASS (device-scoped typed value)");

  response = await request("poll_batch", {
    network_number: 1,
    device_instance: 123,
    use_rpm: true,
    timeout_ms: 10000,
    items: [{
      point_id: "simulated-present-value",
      object_type: selectedPoint.object_type,
      object_instance: selectedPoint.object_instance,
      property_id: 85,
      array_index: 4294967295
    }]
  }, 11);
  const pollItem = response.payload?.items?.[0];
  if (response.kind !== "poll_batch_result"
      || response.payload?.device_instance !== 123
      || response.payload?.item_count !== 1
      || response.payload?.used_rpm !== true
      || pollItem?.point_id !== "simulated-present-value"
      || pollItem?.status !== "success"
      || !Number.isInteger(pollItem?.application_data_length)
      || pollItem.application_data_length <= 0
      || !pollItem?.typed_value) {
    throw new Error("Niagara PollList RPM batch result mismatch: "
      + JSON.stringify(response));
  }
  console.log("Niagara BBacnetDevice.poll PollList: PASS (device-scoped RPM batch)");


  response = await request("read_history", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    first_sequence: 0,
    count: 10,
    timeout_ms: 10000
  }, 12);
  if (response.kind !== "history_read_error"
      || response.payload?.code !== "INVALID_HISTORY_RANGE") {
    throw new Error("Trend Log ReadRange accepted reserved sequence zero: "
      + JSON.stringify(response));
  }
  console.log("Niagara Trend Log ReadRange sequence validation: PASS (zero rejected)");

  response = await request("read_history", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    first_sequence: 1,
    count: 0,
    timeout_ms: 10000
  }, 13);
  if (response.kind !== "history_read_error"
      || response.payload?.code !== "INVALID_HISTORY_RANGE") {
    throw new Error("Trend Log ReadRange accepted an empty record count: "
      + JSON.stringify(response));
  }

  response = await request("read_history", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    first_sequence: 1,
    count: 513,
    timeout_ms: 10000
  }, 14);
  if (response.kind !== "history_read_error"
      || response.payload?.code !== "INVALID_HISTORY_RANGE") {
    throw new Error("Trend Log ReadRange accepted a count above the 512-record bound: "
      + JSON.stringify(response));
  }

  response = await request("read_history", {
    device_instance: 123,
    object_type: selectedPoint.object_type,
    object_instance: selectedPoint.object_instance,
    first_sequence: 1,
    count: 10,
    timeout_ms: 10000
  }, 15);
  if (response.kind !== "history_read_error"
      || response.payload?.code !== "INVALID_HISTORY_RANGE") {
    throw new Error("Trend Log ReadRange accepted a non-TrendLog object: "
      + JSON.stringify(response));
  }
  console.log("Niagara Trend Log ReadRange bounds: PASS (count 0/513 and non-TrendLog rejected)");

  // The pinned BACnet Stack server initializes TrendLog-0 with 1,000
  // retained records and Total_Record_Count=10,000. Read both properties
  // from the live simulator instead of baking the ring-buffer cursor into
  // this test.
  response = await request("read", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    property_id: 145,
    array_index: 4294967295,
    timeout_ms: 10000
  }, 16);
  const totalRecordCount = response.payload?.typed_value?.value;
  if (response.kind !== "read_result" || !Number.isInteger(totalRecordCount)
      || totalRecordCount < 1) {
    throw new Error("TrendLog Total_Record_Count read failed: " + JSON.stringify(response));
  }

  response = await request("read", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    property_id: 141,
    array_index: 4294967295,
    timeout_ms: 10000
  }, 17);
  const retainedRecordCount = response.payload?.typed_value?.value;
  if (response.kind !== "read_result" || !Number.isInteger(retainedRecordCount)
      || retainedRecordCount < 2 || retainedRecordCount > totalRecordCount) {
    throw new Error("TrendLog Record_Count read failed: " + JSON.stringify(response));
  }

  const oldestRetainedSequence = totalRecordCount - retainedRecordCount + 1;
  response = await request("read_history", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    first_sequence: oldestRetainedSequence,
    count: 512,
    timeout_ms: 10000
  }, 18, 12000);
  const firstHistoryPage = response.payload?.records;
  const firstPageCount = response.payload?.item_count;
  if (response.kind !== "history_read_result"
      || response.payload?.first_sequence !== oldestRetainedSequence
      || !Array.isArray(firstHistoryPage)
      || !Number.isInteger(firstPageCount)
      || firstPageCount !== firstHistoryPage.length
      || firstPageCount < 1
      || firstPageCount > 512
      || firstHistoryPage.some((record, index) =>
        record?.sequence !== oldestRetainedSequence + index
        || record?.datum_tag !== 2
        || typeof record?.value !== "number"
        || !Number.isInteger(record?.timestamp?.year)
        || !Number.isInteger(record?.timestamp?.month)
        || !Number.isInteger(record?.timestamp?.day))) {
    throw new Error("Live TrendLog ReadRange page decode failed: "
      + JSON.stringify(response));
  }
  if (response.payload.more_items !== true) {
    throw new Error("TrendLog simulator did not exercise a truncated ReadRange page");
  }

  const nextHistorySequence = oldestRetainedSequence + firstPageCount;
  response = await request("read_history", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    first_sequence: nextHistorySequence,
    count: 512,
    timeout_ms: 10000
  }, 19, 12000);
  const secondHistoryPage = response.payload?.records;
  if (response.kind !== "history_read_result"
      || response.payload?.first_sequence !== nextHistorySequence
      || !Array.isArray(secondHistoryPage)
      || response.payload?.item_count !== secondHistoryPage.length
      || secondHistoryPage.length < 1
      || secondHistoryPage[0]?.sequence !== nextHistorySequence
      || secondHistoryPage.some((record, index) =>
        record?.sequence !== nextHistorySequence + index)
      || firstHistoryPage.some((record) =>
        secondHistoryPage.some((next) => next.sequence === record.sequence))) {
    throw new Error("TrendLog continuation page was not contiguous and duplicate-free: "
      + JSON.stringify(response));
  }
  console.log("BACnet TrendLog live ReadRange: PASS ("
    + firstPageCount + "+" + secondHistoryPage.length
    + " decoded records; APDU truncation and continuation verified)");

  // Exercise the alternate BACnet ReadRange RR_BY_TIME path using a
  // timestamp returned by the live TrendLog, not a synthetic wall-clock value.
  const timeReference = firstHistoryPage[0]?.timestamp;
  if (!timeReference) throw new Error("TrendLog record has no timestamp for RR_BY_TIME");
  response = await request("read_history", {
    device_instance: 123,
    object_type: 20,
    object_instance: 0,
    first_sequence: oldestRetainedSequence,
    count: 10,
    range_mode: "time",
    reference_time: {
      year: timeReference.year,
      month: timeReference.month,
      day: timeReference.day,
      hour: timeReference.hour,
      minute: timeReference.minute,
      second: timeReference.second,
      hundredths: timeReference.hundredths
    },
    timeout_ms: 10000
  }, 20, 12000);
  const timeHistoryRecords = response.payload?.records;
  if (response.kind !== "history_read_result"
      || !Array.isArray(timeHistoryRecords)
      || response.payload?.item_count !== timeHistoryRecords.length
      || timeHistoryRecords.length > 10
      // RR_BY_TIME must return the actual BACnet FirstSequenceNumber.
      // BACnet devices may select the first sample strictly after the
      // reference timestamp; preserve the ACK's sequence and timestamp
      // instead of assuming the requested timestamp is itself a sample.
      || (timeHistoryRecords.length > 0
        && (!Number.isInteger(response.payload?.first_sequence)
          || timeHistoryRecords[0].sequence !== response.payload.first_sequence
          || !timeHistoryRecords[0].timestamp
          || !Number.isInteger(timeHistoryRecords[0].timestamp.year)))
      || timeHistoryRecords.some((record) =>
        !Number.isInteger(record?.sequence)
        || !Number.isInteger(record?.timestamp?.year)
        || !Number.isInteger(record?.timestamp?.month)
        || !Number.isInteger(record?.timestamp?.day))) {
    throw new Error("TrendLog RR_BY_TIME ReadRange failed: " + JSON.stringify(response));
  }
  console.log("BACnet TrendLog RR_BY_TIME: PASS ("
    + timeHistoryRecords.length + " timestamp-selected records)");

  // Expanded fail-closed matrix: malformed sequence/time references and unreviewed fields
  // must be rejected before any ReadRange APDU is sent.
  const invalidHistoryCases = [
    {
      name: "unsupported object type",
      payload: { device_instance: 123, object_type: 19, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 10000 }
    },
    {
      name: "sequence above uint32",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 4294967296, count: 10, timeout_ms: 10000 }
    },
    {
      name: "unknown range mode",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 10000, range_mode: "date" }
    },
    {
      name: "time mode without reference time",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 10000, range_mode: "time" }
    },
    {
      name: "invalid calendar date",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 10000, range_mode: "time",
        reference_time: { year: 2026, month: 2, day: 31, hour: 12,
          minute: 0, second: 0, hundredths: 0 } }
    },
    {
      name: "unreviewed reference-time field",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 10000, range_mode: "time",
        reference_time: { year: 2026, month: 12, day: 16, hour: 12,
          minute: 0, second: 0, hundredths: 0, timezone: "UTC" } }
    },
    {
      name: "timeout differs from configured worker timeout",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 9999 }
    },
    {
      name: "unreviewed top-level field",
      payload: { device_instance: 123, object_type: 20, object_instance: 0,
        first_sequence: 1, count: 10, timeout_ms: 10000, allow_partial: true }
    }
  ];
  let invalidHistorySequence = 21;
  for (const testCase of invalidHistoryCases) {
    response = await request("read_history", testCase.payload, invalidHistorySequence++);
    if (response.kind !== "history_read_error"
        || response.payload?.code !== "INVALID_HISTORY_RANGE") {
      throw new Error("TrendLog ReadRange accepted " + testCase.name + ": "
        + JSON.stringify(response));
    }
  }
  console.log("Niagara TrendLog ReadRange fail-closed matrix: PASS ("
    + invalidHistoryCases.length + " malformed/unsupported request variants rejected)");


  }

  response = await request("stop", {
    stop_version: 1,
    lifecycle_attempt_id: randomUUID()
  }, nextWorkerSequence);
  if (response.kind !== "stop_ack") throw new Error("Worker STOP acknowledgement failed");
  workerStopped = true;
  worker.stdin.end();
  const [exitCode] = await once(worker, "exit");
  if (exitCode !== 0) throw new Error("Worker exited non-zero after STOP: " + exitCode);

  console.log("BACnet simulator discovery IPC: PASS (Who-Is/I-Am -> C Worker -> DiscoveryObservation)");
  console.log("Niagara Object_List enumeration IPC: PASS (" + pointObjects.length + " indexed objects)");
  console.log("Niagara Object_Name phase: PASS (" + objectNames.length
    + " object names, strategy=" + rpmNegotiation.object_name_strategy + ")");
  console.log("Niagara normal Learn property phase: PASS ("
    + objectProperties.length + " ordered property records, strategy="
    + rpmNegotiation.learn_properties_strategy + ")");
  console.log("Niagara RPM capability/APDU negotiation: PASS (RPM="
    + rpmNegotiation.read_property_multiple_supported
    + ", segmentedTransmit=" + rpmNegotiation.segmentation_transmit_supported
    + ", remoteMaxAPDU=" + rpmNegotiation.remote_max_apdu
    + ", localMaxAPDU=" + rpmNegotiation.local_max_apdu
    + ", planMode=" + rpmNegotiation.rpm_plan_mode
    + ", segmentedACKsReassembled=" + String(segmentedAckReassembledCount)
    + ", fallbackGroupSize=" + rpmNegotiation.rpm_initial_group_size + ")");
  console.log("Discovered:", candidate.protocol_address);
} finally {
  if (!workerStopped && worker.exitCode === null) worker.kill("SIGTERM");
  if (simulator.exitCode === null) {
    simulator.kill("SIGTERM");
    await once(simulator, "exit").catch(() => {});
  }
}
