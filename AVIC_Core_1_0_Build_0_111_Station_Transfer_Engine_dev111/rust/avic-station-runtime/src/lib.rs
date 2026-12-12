//! Station-owned point state. Protocol workers report acquisition results;
//! engineering clients read snapshots and never mutate this store directly.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum PointValue {
    Boolean(bool),
    Integer(i64),
    Real(f64),
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Good,
    Uncertain,
    CommLost,
    Fault,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointSnapshot {
    pub point_id: String,
    pub value: Option<PointValue>,
    pub quality: Quality,
    pub source_timestamp_unix_ms: Option<u64>,
    pub generation: u64,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    InvalidPointId,
    StaleGeneration,
    NonFiniteValue,
}

#[derive(Default)]
pub struct StationRuntime {
    points: BTreeMap<String, PointSnapshot>,
}

impl StationRuntime {
    pub fn apply_acquisition(
        &mut self,
        point_id: &str,
        value: PointValue,
        quality: Quality,
        timestamp_unix_ms: u64,
        generation: u64,
        sequence: u64,
    ) -> Result<&PointSnapshot, RuntimeError> {
        if point_id.is_empty() || point_id.len() > 128 {
            return Err(RuntimeError::InvalidPointId);
        }
        if matches!(&value, PointValue::Real(number) if !number.is_finite()) {
            return Err(RuntimeError::NonFiniteValue);
        }
        if let Some(current) = self.points.get(point_id) {
            if generation < current.generation
                || (generation == current.generation && sequence <= current.sequence)
            {
                return Err(RuntimeError::StaleGeneration);
            }
        }
        let snapshot = PointSnapshot {
            point_id: point_id.to_owned(),
            value: Some(value),
            quality,
            source_timestamp_unix_ms: Some(timestamp_unix_ms),
            generation,
            sequence,
        };
        self.points.insert(point_id.to_owned(), snapshot);
        Ok(self.points.get(point_id).expect("inserted point must exist"))
    }

    pub fn mark_comm_lost(
        &mut self,
        point_id: &str,
        generation: u64,
        sequence: u64,
    ) -> Result<&PointSnapshot, RuntimeError> {
        if point_id.is_empty() || point_id.len() > 128 {
            return Err(RuntimeError::InvalidPointId);
        }
        if let Some(current) = self.points.get(point_id) {
            if generation < current.generation
                || (generation == current.generation && sequence <= current.sequence)
            {
                return Err(RuntimeError::StaleGeneration);
            }
        }
        let previous = self.points.get(point_id);
        let snapshot = PointSnapshot {
            point_id: point_id.to_owned(),
            value: previous.and_then(|point| point.value.clone()),
            quality: Quality::CommLost,
            source_timestamp_unix_ms: previous.and_then(|point| point.source_timestamp_unix_ms),
            generation,
            sequence,
        };
        self.points.insert(point_id.to_owned(), snapshot);
        Ok(self.points.get(point_id).expect("inserted point must exist"))
    }

    pub fn point(&self, point_id: &str) -> Option<&PointSnapshot> {
        self.points.get(point_id)
    }

    pub fn points(&self) -> impl Iterator<Item = &PointSnapshot> {
        self.points.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_values_and_rejects_stale_worker_generation() {
        let mut runtime = StationRuntime::default();
        runtime.apply_acquisition("ahu.supply_temp", PointValue::Real(21.5),
            Quality::Good, 100, 4, 1).unwrap();
        assert_eq!(
            runtime.apply_acquisition("ahu.supply_temp", PointValue::Real(22.0),
                Quality::Good, 101, 3, 9),
            Err(RuntimeError::StaleGeneration)
        );
        assert_eq!(runtime.point("ahu.supply_temp").unwrap().generation, 4);
    }

    #[test]
    fn rejects_nan_and_marks_communication_loss() {
        let mut runtime = StationRuntime::default();
        assert_eq!(
            runtime.apply_acquisition("p", PointValue::Real(f64::NAN),
                Quality::Good, 1, 1, 1),
            Err(RuntimeError::NonFiniteValue)
        );
        runtime.apply_acquisition("p", PointValue::Integer(1),
            Quality::Good, 1, 1, 1).unwrap();
        assert_eq!(runtime.mark_comm_lost("p", 1, 2).unwrap().quality, Quality::CommLost);
    }
}
