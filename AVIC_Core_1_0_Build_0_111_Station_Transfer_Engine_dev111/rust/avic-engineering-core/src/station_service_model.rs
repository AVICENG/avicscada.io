//! Station-owned history and schedule configuration contracts.
//!
//! These are engineering configuration records, not runtime samples or an
//! execution engine. Runtime acquisition, persistence, evaluation and writes
//! remain separate Station Runtime responsibilities. Durable configuration is
//! committed through TransactionalEngineeringStore with the Station generation.
use crate::station_model::{
    Point, PointAccess, PointOwner, PointValueType, ScalarType, StationDomainDocument,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const STATION_SERVICES_SCHEMA_VERSION: u16 = 1;
pub const MAX_STATION_SERVICES: usize = 100_000;
pub const MAX_WEEKLY_PERIODS: usize = 10_000;

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationServicesDocument {
    pub schema_version: u16,
    pub project_id: String,
    pub application_id: String,
    pub station_id: String,
    pub revision: u64,
    pub histories: Vec<HistoryConfig>,
    pub schedules: Vec<ScheduleConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryConfig {
    pub id: String,
    pub name: String,
    pub revision: u64,
    /// Stable canonical Station Point ID. Never a display name or live value.
    pub source_point_id: String,
    pub enabled: bool,
    pub sampling: HistorySampling,
    pub retention: HistoryRetention,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistorySampling {
    OnChange { deadband: Option<ExactDecimal> },
    Periodic { interval_ms: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoryRetention {
    Forever,
    MaxRecords { records: u64 },
    MaxAge { seconds: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExactDecimal {
    /// Value = coefficient / 10^scale. Avoids binary floating-point drift.
    pub coefficient: i64,
    pub scale: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleConfig {
    pub id: String,
    pub name: String,
    pub revision: u64,
    /// IANA timezone identifier; timezone database validation is runtime-owned.
    pub timezone: String,
    pub enabled: bool,
    pub target_point_ids: Vec<String>,
    pub weekly_periods: Vec<WeeklyPeriod>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeeklyPeriod {
    /// Monday=0 ... Sunday=6. Empty or duplicate day lists are invalid.
    pub days: Vec<u8>,
    pub start_minute: u16,
    pub end_minute: u16,
    pub value: ScheduleValue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ScheduleValue {
    Bool(bool),
    Signed(i64),
    Unsigned(u64),
    Decimal(ExactDecimal),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StationServicesError {
    UnsupportedSchema(u16),
    InvalidStationId,
    UnknownStation(String),
    InvalidDocumentRevision,
    TooManyServices,
    InvalidId(String),
    DuplicateId(String),
    InvalidName(String),
    InvalidServiceRevision(String),
    UnknownPoint(String),
    HistoryPointMustBePhysicalOrVirtual(String),
    InvalidSampling(String),
    InvalidRetention(String),
    InvalidDecimal(String),
    InvalidScheduleTimezone(String),
    EmptyScheduleTargets(String),
    DuplicateScheduleTarget(String),
    ScheduleTargetNotWritable(String),
    ScheduleValueTypeMismatch {
        schedule_id: String,
        point_id: String,
    },
    TooManyWeeklyPeriods(String),
    InvalidWeekday(String),
    InvalidWeeklyTime(String),
    OverlappingWeeklyPeriods(String),
    InvalidScheduleValue(String),
}

/// Validate service references against the canonical Station document.
/// No service can create a Point, Device, runtime history or schedule output.
pub fn validate_station_services(
    station_document: &StationDomainDocument,
    services: &StationServicesDocument,
) -> Result<(), StationServicesError> {
    if services.schema_version != STATION_SERVICES_SCHEMA_VERSION {
        return Err(StationServicesError::UnsupportedSchema(
            services.schema_version,
        ));
    }
    if !valid_id(&services.project_id)
        || !valid_id(&services.application_id)
        || !valid_id(&services.station_id)
    {
        return Err(StationServicesError::InvalidStationId);
    }
    if station_document.project_id != services.project_id
        || station_document.application_id != services.application_id
    {
        return Err(StationServicesError::InvalidStationId);
    }
    if services.revision == 0 {
        return Err(StationServicesError::InvalidDocumentRevision);
    }
    let station = station_document
        .stations
        .iter()
        .find(|station| station.id == services.station_id)
        .ok_or_else(|| StationServicesError::UnknownStation(services.station_id.clone()))?;
    if services.histories.len() + services.schedules.len() > MAX_STATION_SERVICES {
        return Err(StationServicesError::TooManyServices);
    }

    let points: std::collections::BTreeMap<&str, &Point> = station
        .points
        .iter()
        .map(|point| (point.id.as_str(), point))
        .collect();
    let mut ids = BTreeSet::new();

    for history in &services.histories {
        validate_identity(&mut ids, &history.id, &history.name, history.revision)?;
        let point = points
            .get(history.source_point_id.as_str())
            .ok_or_else(|| StationServicesError::UnknownPoint(history.source_point_id.clone()))?;
        if !matches!(
            &point.owner,
            PointOwner::Physical { .. } | PointOwner::Virtual
        ) {
            return Err(StationServicesError::HistoryPointMustBePhysicalOrVirtual(
                history.id.clone(),
            ));
        }
        match &history.sampling {
            HistorySampling::OnChange { deadband } => {
                if deadband.is_some_and(|value| !valid_decimal(value) || value.coefficient < 0) {
                    return Err(StationServicesError::InvalidSampling(history.id.clone()));
                }
            }
            HistorySampling::Periodic { interval_ms } if *interval_ms == 0 => {
                return Err(StationServicesError::InvalidSampling(history.id.clone()));
            }
            HistorySampling::Periodic { .. } => {}
        }
        match &history.retention {
            HistoryRetention::Forever => {}
            HistoryRetention::MaxRecords { records } if *records > 0 => {}
            HistoryRetention::MaxAge { seconds } if *seconds > 0 => {}
            _ => return Err(StationServicesError::InvalidRetention(history.id.clone())),
        }
    }

    for schedule in &services.schedules {
        validate_identity(&mut ids, &schedule.id, &schedule.name, schedule.revision)?;
        if schedule.timezone.trim().is_empty() || schedule.timezone.len() > 128 {
            return Err(StationServicesError::InvalidScheduleTimezone(
                schedule.id.clone(),
            ));
        }
        if schedule.target_point_ids.is_empty() {
            return Err(StationServicesError::EmptyScheduleTargets(
                schedule.id.clone(),
            ));
        }
        let mut targets = BTreeSet::new();
        for point_id in &schedule.target_point_ids {
            if !targets.insert(point_id.as_str()) {
                return Err(StationServicesError::DuplicateScheduleTarget(
                    schedule.id.clone(),
                ));
            }
            let point = points
                .get(point_id.as_str())
                .ok_or_else(|| StationServicesError::UnknownPoint(point_id.clone()))?;
            if !matches!(
                point.access,
                PointAccess::WriteOnly | PointAccess::ReadWrite
            ) {
                return Err(StationServicesError::ScheduleTargetNotWritable(
                    point_id.clone(),
                ));
            }
        }
        if schedule.weekly_periods.len() > MAX_WEEKLY_PERIODS {
            return Err(StationServicesError::TooManyWeeklyPeriods(
                schedule.id.clone(),
            ));
        }
        let mut occupied: BTreeSet<(u8, u16)> = BTreeSet::new();
        for period in &schedule.weekly_periods {
            if period.days.is_empty()
                || period.days.iter().any(|day| *day > 6)
                || period.days.iter().collect::<BTreeSet<_>>().len() != period.days.len()
            {
                return Err(StationServicesError::InvalidWeekday(schedule.id.clone()));
            }
            if period.start_minute >= period.end_minute || period.end_minute > 1440 {
                return Err(StationServicesError::InvalidWeeklyTime(schedule.id.clone()));
            }
            if !valid_schedule_value(&period.value) {
                return Err(StationServicesError::InvalidScheduleValue(
                    schedule.id.clone(),
                ));
            }
            for point_id in &schedule.target_point_ids {
                let point = points[point_id.as_str()];
                if !schedule_value_matches_point(&period.value, &point.value_type) {
                    return Err(StationServicesError::ScheduleValueTypeMismatch {
                        schedule_id: schedule.id.clone(),
                        point_id: point_id.clone(),
                    });
                }
            }
            for day in &period.days {
                for minute in period.start_minute..period.end_minute {
                    if !occupied.insert((*day, minute)) {
                        return Err(StationServicesError::OverlappingWeeklyPeriods(
                            schedule.id.clone(),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn validate_identity(
    ids: &mut BTreeSet<String>,
    id: &str,
    name: &str,
    revision: u64,
) -> Result<(), StationServicesError> {
    if !valid_id(id) {
        return Err(StationServicesError::InvalidId(id.to_owned()));
    }
    if !ids.insert(id.to_owned()) {
        return Err(StationServicesError::DuplicateId(id.to_owned()));
    }
    if name.trim().is_empty() || name.len() > 256 {
        return Err(StationServicesError::InvalidName(id.to_owned()));
    }
    if revision == 0 {
        return Err(StationServicesError::InvalidServiceRevision(id.to_owned()));
    }
    Ok(())
}

fn valid_decimal(value: ExactDecimal) -> bool {
    value.scale <= 9
}

fn valid_schedule_value(value: &ScheduleValue) -> bool {
    match value {
        ScheduleValue::Decimal(value) => valid_decimal(*value),
        ScheduleValue::Text(value) => value.len() <= 4096,
        _ => true,
    }
}

fn schedule_value_matches_point(value: &ScheduleValue, point_type: &PointValueType) -> bool {
    matches!(
        (value, point_type.scalar),
        (ScheduleValue::Bool(_), ScalarType::Bool)
            | (ScheduleValue::Signed(_), ScalarType::I32 | ScalarType::I64)
            | (
                ScheduleValue::Unsigned(_),
                ScalarType::U32 | ScalarType::U64
            )
            | (ScheduleValue::Decimal(_), ScalarType::F32 | ScalarType::F64)
            | (ScheduleValue::Text(_), ScalarType::String)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::station_model::{
        validate_station_document, Device, DeviceOrigin, DriverInstance, DriverManifest, Network,
        NetworkKind, Point, PointAccess, PointDirection, PointOwner, PointValueType, ProtocolId,
        QualitySemantics, ScalarType, Station, TransportBinding, TransportKind, UnitDimension,
        STATION_MODEL_SCHEMA_VERSION,
    };

    fn fixture() -> (StationDomainDocument, StationServicesDocument) {
        let station_document = StationDomainDocument {
            schema_version: STATION_MODEL_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "app-a".into(),
            application_revision: 1,
            revision: 1,
            driver_catalog: vec![DriverManifest {
                id: "bacnet-ip".into(),
                version: 1,
                protocol: ProtocolId("bacnet".into()),
                supported_transports: vec![TransportKind::Ip],
            }],
            stations: vec![Station {
                id: "station-a".into(),
                name: "Main Station".into(),
                revision: 1,
                networks: vec![Network {
                    id: "network-a".into(),
                    name: "Building LAN".into(),
                    revision: 1,
                    kind: NetworkKind::Ip,
                    drivers: vec![DriverInstance {
                        id: "driver-a".into(),
                        name: "BACnet".into(),
                        revision: 1,
                        manifest_id: "bacnet-ip".into(),
                        manifest_version: 1,
                        transport: TransportBinding::Ip {
                            host: "127.0.0.1".into(),
                            port: 47808,
                        },
                        devices: vec![Device {
                            id: "device-a".into(),
                            name: "Controller".into(),
                            revision: 1,
                            protocol_address: "device:1".into(),
                            origin: DeviceOrigin::Unknown,
                            verified_identity: None,
                            port_id: None,
                        }],
                        bacnet_ports: vec![],
                    }],
                }],
                points: vec![
                    Point {
                        id: "temp".into(),
                        name: "Temperature".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::F64,
                            dimension: UnitDimension::Temperature,
                            unit_code: "degC".into(),
                        },
                        direction: PointDirection::Input,
                        access: PointAccess::ReadOnly,
                        owner: PointOwner::Physical {
                            network_id: "network-a".into(),
                            driver_id: "driver-a".into(),
                            device_id: "device-a".into(),
                            source_binding: "analog-input:1/present-value".into(),
                        },
                        quality_semantics: QualitySemantics::ReportedBySource,
                        bacnet_proxy: None,
                    },
                    Point {
                        id: "occupied".into(),
                        name: "Occupied".into(),
                        revision: 1,
                        value_type: PointValueType {
                            scalar: ScalarType::Bool,
                            dimension: UnitDimension::Dimensionless,
                            unit_code: "none".into(),
                        },
                        direction: PointDirection::Bidirectional,
                        access: PointAccess::ReadWrite,
                        owner: PointOwner::Virtual,
                        quality_semantics: QualitySemantics::NotProvidedBySource,
                        bacnet_proxy: None,
                    },
                ],
                bacnet_schedules: vec![],
            }],
            discovery_inbox: vec![],
        };
        let services = StationServicesDocument {
            schema_version: STATION_SERVICES_SCHEMA_VERSION,
            project_id: "project-a".into(),
            application_id: "app-a".into(),
            station_id: "station-a".into(),
            revision: 1,
            histories: vec![HistoryConfig {
                id: "history-temp".into(),
                name: "Temperature History".into(),
                revision: 1,
                source_point_id: "temp".into(),
                enabled: true,
                sampling: HistorySampling::Periodic {
                    interval_ms: 60_000,
                },
                retention: HistoryRetention::MaxAge { seconds: 2_592_000 },
            }],
            schedules: vec![ScheduleConfig {
                id: "schedule-occupied".into(),
                name: "Occupancy Schedule".into(),
                revision: 1,
                timezone: "Europe/Amsterdam".into(),
                enabled: true,
                target_point_ids: vec!["occupied".into()],
                weekly_periods: vec![WeeklyPeriod {
                    days: vec![0, 1, 2, 3, 4],
                    start_minute: 480,
                    end_minute: 1080,
                    value: ScheduleValue::Bool(true),
                }],
            }],
        };
        (station_document, services)
    }

    #[test]
    fn validates_history_and_schedule_references_to_canonical_station_points() {
        let (station, services) = fixture();
        assert_eq!(validate_station_document(&station), Ok(()));
        assert_eq!(validate_station_services(&station, &services), Ok(()));
    }

    #[test]
    fn rejects_history_with_unknown_point() {
        let (station, mut services) = fixture();
        services.histories[0].source_point_id = "missing".into();
        assert_eq!(
            validate_station_services(&station, &services),
            Err(StationServicesError::UnknownPoint("missing".into()))
        );
    }

    #[test]
    fn rejects_schedule_target_without_write_access() {
        let (station, mut services) = fixture();
        services.schedules[0].target_point_ids = vec!["temp".into()];
        assert_eq!(
            validate_station_services(&station, &services),
            Err(StationServicesError::ScheduleTargetNotWritable(
                "temp".into()
            ))
        );
    }

    #[test]
    fn rejects_schedule_value_with_wrong_point_scalar_type() {
        let (station, mut services) = fixture();
        services.schedules[0].weekly_periods[0].value = ScheduleValue::Signed(1);
        assert!(matches!(
            validate_station_services(&station, &services),
            Err(StationServicesError::ScheduleValueTypeMismatch { .. })
        ));
    }

    #[test]
    fn rejects_overlapping_periods_on_the_same_weekday() {
        let (station, mut services) = fixture();
        let mut overlapping = services.schedules[0].weekly_periods[0].clone();
        overlapping.start_minute = 900;
        overlapping.end_minute = 1200;
        services.schedules[0].weekly_periods.push(overlapping);
        assert_eq!(
            validate_station_services(&station, &services),
            Err(StationServicesError::OverlappingWeeklyPeriods(
                "schedule-occupied".into()
            ))
        );
    }

    #[test]
    fn rejects_duplicate_ids_across_history_and_schedule_namespaces() {
        let (station, mut services) = fixture();
        services.schedules[0].id = services.histories[0].id.clone();
        assert_eq!(
            validate_station_services(&station, &services),
            Err(StationServicesError::DuplicateId("history-temp".into()))
        );
    }
}
