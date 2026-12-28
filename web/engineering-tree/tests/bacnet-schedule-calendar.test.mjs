import assert from "node:assert/strict";
import test from "node:test";

import {
  bacnetCalendarImportCandidate,
  bacnetScheduleCalendarCandidates,
} from "../bacnet-schedule-calendar.js";

const context = {
  appId: "app-a",
  stationId: "station-a",
  deviceInstance: 1001,
};

const calendar = {
  object_type: 6,
  object_instance: 4,
  name: { value: "Holiday Calendar" },
  properties: [
    { property_id: 28, typed_value: { value: "Site holidays" } },
  ],
};

test("Calendar import candidate keeps Device identity and Niagara name/description", () => {
  assert.deepEqual(bacnetCalendarImportCandidate(context, calendar), {
    calendar_id: "bacnet.calendar.1001.4",
    calendar_name: "Holiday Calendar",
    object_instance: 4,
    description: "Site holidays",
  });
});

test("Schedule import selects referenced Calendars and skips existing Station nodes", () => {
  const scheduleDetails = {
    exception_events: [
      { typed_value: { value: { period: { kind: "calendar_reference", value: { object_type: 6, instance: 4 } } } } },
      { typed_value: { value: { period: { kind: "calendar_reference", value: { object_type: 6, instance: 5 } } } } },
      { period: { kind: "date_range", value: { start: {}, end: {} } } },
    ],
  };
  const discovery = {
    complete: true,
    payload: {
      objects: [
        calendar,
        { object_type: 6, object_instance: 5, name: { value: "Shutdown Days" } },
        { object_type: 17, object_instance: 7, name: { value: "Occupied" } },
      ],
    },
  };
  const existing = new Set([
    "calendar/app-a/station-a/bacnet.calendar.1001.4",
  ]);
  assert.deepEqual(
    bacnetScheduleCalendarCandidates(context, scheduleDetails, discovery, existing),
    [{
      calendar_id: "bacnet.calendar.1001.5",
      calendar_name: "Shutdown Days",
      object_instance: 5,
    }],
  );
});

test("Schedule import refuses unresolved or incomplete CalendarReference discovery", () => {
  const scheduleDetails = {
    exception_events: [
      { typed_value: { value: { period: { kind: "calendar_reference", value: { object_type: 6, instance: 99 } } } } },
    ],
  };
  assert.throws(
    () => bacnetScheduleCalendarCandidates(context, scheduleDetails, {
      complete: false,
      payload: { objects: [] },
    }),
    /Read all Schedule\/Calendar Object_List pages/,
  );
  assert.throws(
    () => bacnetScheduleCalendarCandidates(context, scheduleDetails, {
      complete: true,
      payload: { objects: [] },
    }),
    /Calendar Object 99 is not present/,
  );
});

test("Schedule import rejects malformed CalendarReference object identifiers", () => {
  for (const value of [
    { object_type: 17, instance: 4 },
    { object_type: 6, instance: null },
    { object_type: 6, instance: 4_194_303 },
  ]) {
    assert.throws(
      () => bacnetScheduleCalendarCandidates(context, {
        exception_events: [
          { typed_value: { value: { period: { kind: "calendar_reference", value } } } },
        ],
      }, { complete: true, payload: { objects: [calendar] } }),
      /invalid CalendarReference/,
    );
  }
});
