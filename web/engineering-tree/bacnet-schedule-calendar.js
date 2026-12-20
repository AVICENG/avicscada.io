export function bacnetCalendarImportCandidate(context, item) {
  const name = String(item.name?.value ?? item.name?.typed_value?.value ?? ("Calendar " + item.object_instance));
  const descriptionProperty = (item.properties || []).find(property => Number(property.property_id) === 28);
  const description = descriptionProperty?.typed_value?.value;
  return {
    calendar_id: "bacnet.calendar." + String(context.deviceInstance) + "." + String(item.object_instance),
    calendar_name: name,
    object_instance: Number(item.object_instance),
    ...(typeof description === "string" ? { description } : {})
  };
}

export function bacnetScheduleCalendarCandidates(
  context, scheduleDetails, discovery, existingCalendarNodeIds = new Set()
) {
  const references = new Set();
  for (const event of scheduleDetails?.exception_events || []) {
    const period = event?.period ?? event?.typed_value?.value?.period;
    if (period?.kind === "calendar_reference") {
      const reference = period.value;
      const instance = Number(reference?.instance);
      if (Number(reference?.object_type) !== 6
        || reference?.instance === null
        || reference?.instance === undefined
        || !Number.isInteger(instance)
        || instance < 0
        || instance > 4_194_302) {
        throw new Error("Schedule contains an invalid CalendarReference.");
      }
      references.add(instance);
    }
  }
  if (references.size > 0 && !discovery?.complete) {
    throw new Error("Read all Schedule/Calendar Object_List pages before importing CalendarReferences.");
  }
  const candidates = [];
  for (const instance of references) {
    const calendar = (discovery?.payload?.objects || []).find(candidate =>
      Number(candidate.object_type) === 6 && Number(candidate.object_instance) === instance
    );
    if (!calendar) {
      throw new Error("Calendar Object " + String(instance) + " is not present in the completed discovery list.");
    }
    const candidate = bacnetCalendarImportCandidate(context, calendar);
    const nodeId = "calendar/" + context.appId + "/" + context.stationId + "/" + candidate.calendar_id;
    if (!existingCalendarNodeIds.has(nodeId)) candidates.push(candidate);
  }
  return candidates;
}
