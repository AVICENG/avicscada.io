//! Deterministic FBD execution owned by the Rust Station Runtime.
//!
//! The Engineering Core compiles and validates graphs. This module executes
//! only the versioned IR and never performs physical I/O or issues commands.

use avic_engineering_core::{
    compile_graph, standard_logic_block_registry, BlockTypeRegistry, CompiledBlock, FbdGraph,
    FbdIr, GraphBlock, GraphConnection, FBD_COMPILER_VERSION, FBD_IR_SCHEMA_VERSION,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub const MAX_FBD_BLOCKS_PER_TICK: usize = 100_000;
pub const MAX_FBD_CONNECTIONS: usize = 500_000;
pub const MAX_FBD_ARTIFACT_ID_BYTES: usize = 256;

/// Fixed-period scan scheduler. Late scans are coalesced: it never emits a
/// burst of catch-up executions that could violate control-loop budgets.
#[derive(Clone, Debug)]
pub struct FbdScanScheduler {
    period: Duration,
    next_deadline: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FbdScheduleDecision {
    pub due: bool,
    pub skipped_periods: u32,
}

impl FbdScanScheduler {
    pub fn new(period: Duration, first_deadline: Instant) -> Result<Self, FbdExecutionError> {
        if period < Duration::from_millis(1) || period > Duration::from_secs(60) {
            return Err(FbdExecutionError::InvalidLimits);
        }
        Ok(Self {
            period,
            next_deadline: first_deadline,
        })
    }

    pub fn next_deadline(&self) -> Instant {
        self.next_deadline
    }

    pub fn poll(&mut self, now: Instant) -> Result<FbdScheduleDecision, FbdExecutionError> {
        if now < self.next_deadline {
            return Ok(FbdScheduleDecision {
                due: false,
                skipped_periods: 0,
            });
        }
        let late = now.duration_since(self.next_deadline);
        let skipped_u128 = late.as_nanos() / self.period.as_nanos();
        let skipped_periods =
            u32::try_from(skipped_u128).map_err(|_| FbdExecutionError::ScheduleOverflow)?;
        let periods_to_advance = skipped_periods
            .checked_add(1)
            .ok_or(FbdExecutionError::ScheduleOverflow)?;
        let advance = self
            .period
            .checked_mul(periods_to_advance)
            .ok_or(FbdExecutionError::ScheduleOverflow)?;
        self.next_deadline = self
            .next_deadline
            .checked_add(advance)
            .ok_or(FbdExecutionError::ScheduleOverflow)?;
        Ok(FbdScheduleDecision {
            due: true,
            skipped_periods,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FbdQuality {
    Good,
    Uncertain,
    Bad,
    CommLost,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FbdValue {
    Bool(bool),
    F64(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FbdSignal {
    pub value: Option<FbdValue>,
    pub quality: FbdQuality,
    pub source_timestamp_ns: Option<u64>,
    pub sequence: u64,
    pub generation: u64,
    pub artifact_id: String,
}

impl FbdSignal {
    pub fn good(
        value: bool,
        source_timestamp_ns: Option<u64>,
        sequence: u64,
        generation: u64,
        artifact_id: impl Into<String>,
    ) -> Self {
        Self {
            value: Some(FbdValue::Bool(value)),
            quality: FbdQuality::Good,
            source_timestamp_ns,
            sequence,
            generation,
            artifact_id: artifact_id.into(),
        }
    }

    pub fn good_f64(
        value: f64,
        source_timestamp_ns: Option<u64>,
        sequence: u64,
        generation: u64,
        artifact_id: impl Into<String>,
    ) -> Self {
        Self {
            value: Some(FbdValue::F64(value)),
            quality: FbdQuality::Good,
            source_timestamp_ns,
            sequence,
            generation,
            artifact_id: artifact_id.into(),
        }
    }

    fn unavailable(quality: FbdQuality, sequence: u64, generation: u64, artifact_id: &str) -> Self {
        Self {
            value: None,
            quality,
            source_timestamp_ns: None,
            sequence,
            generation,
            artifact_id: artifact_id.to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FbdTickResult {
    pub tick_sequence: u64,
    pub generation: u64,
    pub artifact_id: String,
    /// Internal block outputs, keyed by (block_id, port_id).
    pub outputs: BTreeMap<(String, String), FbdSignal>,
    /// External output blocks expose proposals only. Station Runtime must pass
    /// them through Command Engine authority, lease, arbitration, validation,
    /// interlocks, audit and readback before any physical write is possible.
    pub external_outputs: BTreeMap<String, FbdSignal>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FbdExecutionError {
    UnsupportedIrVersion,
    InvalidIdentity,
    InvalidLimits,
    InvalidCompiledGraph,
    InvalidCompiledIr,
    InvalidSignalQuality,
    InvalidNumericValue,
    InvalidSignalSequence,
    TooManyBlocks,
    TooManyConnections,
    DuplicateBlockId(String),
    UnknownBlockType {
        block_id: String,
        type_id: String,
        version: u32,
    },
    StatefulMetadataMismatch(String),
    UnsupportedBlockType {
        block_id: String,
        type_id: String,
    },
    InvalidCombinationalOrder,
    InvalidConnection(String),
    UnknownExternalInput(String),
    WrongExternalInputPort(String),
    StaleGeneration {
        expected: u64,
        received: u64,
    },
    WrongArtifact,
    StaleInputSequence {
        current: u64,
        received: u64,
    },
    RuntimeFaulted,
    ExecutionBudgetExceeded,
    TickSequenceOverflow,
    ScheduleOverflow,
}

#[derive(Clone, Debug)]
struct RuntimeBlock {
    descriptor: CompiledBlock,
    ports: BTreeSet<String>,
    output_ports: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct ExternalInput {
    signal: FbdSignal,
    received_at: Instant,
}

#[derive(Clone, Debug)]
pub struct FbdExecutionEngine {
    generation: u64,
    artifact_id: String,
    blocks: BTreeMap<String, RuntimeBlock>,
    incoming: BTreeMap<(String, String), (String, String)>,
    combinational_order: Vec<String>,
    stateful_blocks: Vec<String>,
    external_inputs: BTreeMap<String, ExternalInput>,
    delay_state: BTreeMap<String, FbdSignal>,
    tick_sequence: u64,
    max_blocks_per_tick: usize,
    execution_budget: Duration,
    /// Monotonic freshness bound. A silent/disconnected source becomes COMM_LOST
    /// instead of leaving its last GOOD sample active indefinitely.
    input_stale_after: Duration,
    faulted: bool,
}

impl FbdExecutionEngine {
    pub fn new(
        registry: &BlockTypeRegistry,
        ir: FbdIr,
        generation: u64,
        artifact_id: impl Into<String>,
        max_blocks_per_tick: usize,
        execution_budget: Duration,
    ) -> Result<Self, FbdExecutionError> {
        let artifact_id = artifact_id.into();
        if generation == 0
            || artifact_id.trim().is_empty()
            || artifact_id.len() > MAX_FBD_ARTIFACT_ID_BYTES
        {
            return Err(FbdExecutionError::InvalidIdentity);
        }
        if ir.schema_version != FBD_IR_SCHEMA_VERSION || ir.compiler_version != FBD_COMPILER_VERSION
        {
            return Err(FbdExecutionError::UnsupportedIrVersion);
        }
        // Treat IR as untrusted input at the Runtime boundary: reconstruct the
        // graph and recompile it, rejecting forged ordering or malformed edges.
        let graph = FbdGraph {
            blocks: ir
                .blocks
                .iter()
                .map(|block| GraphBlock {
                    id: block.id.clone(),
                    type_id: block.type_id.clone(),
                    type_version: block.type_version,
                })
                .collect(),
            connections: ir
                .connections
                .iter()
                .map(|connection| GraphConnection {
                    id: connection.id.clone(),
                    source_block_id: connection.source_block_id.clone(),
                    source_port_id: connection.source_port_id.clone(),
                    target_block_id: connection.target_block_id.clone(),
                    target_port_id: connection.target_port_id.clone(),
                })
                .collect(),
        };
        let canonical_ir =
            compile_graph(registry, &graph).map_err(|_| FbdExecutionError::InvalidCompiledGraph)?;
        if canonical_ir != ir {
            return Err(FbdExecutionError::InvalidCompiledIr);
        }
        if max_blocks_per_tick == 0
            || max_blocks_per_tick > MAX_FBD_BLOCKS_PER_TICK
            || execution_budget.is_zero()
            || execution_budget > Duration::from_secs(60)
        {
            return Err(FbdExecutionError::InvalidLimits);
        }
        if ir.blocks.len() > MAX_FBD_BLOCKS_PER_TICK {
            return Err(FbdExecutionError::TooManyBlocks);
        }
        if ir.connections.len() > MAX_FBD_CONNECTIONS {
            return Err(FbdExecutionError::TooManyConnections);
        }

        // Execution semantics are bound to the reviewed built-in contracts;
        // a caller cannot register a different interface under a built-in ID.
        let builtin_registry =
            standard_logic_block_registry().map_err(|_| FbdExecutionError::InvalidCompiledGraph)?;
        let mut blocks = BTreeMap::new();
        let mut delay_state = BTreeMap::new();
        for block in ir.blocks {
            if blocks.contains_key(&block.id) {
                return Err(FbdExecutionError::DuplicateBlockId(block.id));
            }
            let descriptor = registry
                .get(&block.type_id, block.type_version)
                .ok_or_else(|| FbdExecutionError::UnknownBlockType {
                    block_id: block.id.clone(),
                    type_id: block.type_id.clone(),
                    version: block.type_version,
                })?;
            if descriptor.stateful != block.stateful {
                return Err(FbdExecutionError::StatefulMetadataMismatch(block.id));
            }
            let canonical_descriptor = builtin_registry
                .get(&block.type_id, block.type_version)
                .ok_or_else(|| FbdExecutionError::UnsupportedBlockType {
                    block_id: block.id.clone(),
                    type_id: block.type_id.clone(),
                })?;
            if descriptor != canonical_descriptor {
                return Err(FbdExecutionError::UnsupportedBlockType {
                    block_id: block.id.clone(),
                    type_id: block.type_id.clone(),
                });
            }
            let supported = matches!(
                block.type_id.as_str(),
                "avic.logic.and"
                    | "avic.logic.or"
                    | "avic.logic.not"
                    | "avic.logic.delay"
                    | "avic.io.bool_input"
                    | "avic.io.float64_input"
                    | "avic.io.bool_output"
                    | "avic.io.float64_output"
                    | "avic.math.add"
                    | "avic.math.subtract"
                    | "avic.math.multiply"
                    | "avic.math.divide"
                    | "avic.math.minimum"
                    | "avic.math.maximum"
                    | "avic.math.average"
                    | "avic.math.absolute"
                    | "avic.compare.equal"
                    | "avic.compare.not_equal"
                    | "avic.compare.greater_than"
                    | "avic.compare.greater_than_equal"
                    | "avic.compare.less_than"
                    | "avic.compare.less_than_equal"
                    | "avic.logic.xor"
            );
            if !supported {
                return Err(FbdExecutionError::UnsupportedBlockType {
                    block_id: block.id.clone(),
                    type_id: block.type_id,
                });
            }
            let ports = descriptor
                .ports
                .iter()
                .map(|port| port.id.clone())
                .collect();
            let output_ports = descriptor
                .ports
                .iter()
                .filter(|port| port.direction == avic_engineering_core::PortDirection::Output)
                .map(|port| port.id.clone())
                .collect();
            if descriptor.stateful {
                delay_state.insert(
                    block.id.clone(),
                    FbdSignal::unavailable(FbdQuality::CommLost, 0, generation, &artifact_id),
                );
            }
            blocks.insert(
                block.id.clone(),
                RuntimeBlock {
                    descriptor: block,
                    ports,
                    output_ports,
                },
            );
        }

        let mut incoming = BTreeMap::new();
        for connection in ir.connections {
            if !blocks.contains_key(&connection.source_block_id)
                || !blocks.contains_key(&connection.target_block_id)
                || !blocks[&connection.source_block_id]
                    .ports
                    .contains(&connection.source_port_id)
                || !blocks[&connection.target_block_id]
                    .ports
                    .contains(&connection.target_port_id)
                || incoming
                    .insert(
                        (
                            connection.target_block_id.clone(),
                            connection.target_port_id.clone(),
                        ),
                        (
                            connection.source_block_id.clone(),
                            connection.source_port_id.clone(),
                        ),
                    )
                    .is_some()
            {
                return Err(FbdExecutionError::InvalidConnection(connection.id));
            }
        }

        let order_ids: BTreeSet<&str> = ir.combinational_order.iter().map(String::as_str).collect();
        if order_ids.len() != ir.combinational_order.len()
            || ir
                .combinational_order
                .iter()
                .any(|id| blocks.get(id).is_none_or(|block| block.descriptor.stateful))
        {
            return Err(FbdExecutionError::InvalidCombinationalOrder);
        }
        let stateful_ids: BTreeSet<&str> = ir.stateful_blocks.iter().map(String::as_str).collect();
        if stateful_ids.len() != ir.stateful_blocks.len()
            || ir.stateful_blocks.iter().any(|id| {
                blocks
                    .get(id)
                    .is_none_or(|block| !block.descriptor.stateful)
            })
        {
            return Err(FbdExecutionError::InvalidCombinationalOrder);
        }

        Ok(Self {
            generation,
            artifact_id,
            blocks,
            incoming,
            combinational_order: ir.combinational_order,
            stateful_blocks: ir.stateful_blocks,
            external_inputs: BTreeMap::new(),
            delay_state,
            tick_sequence: 0,
            max_blocks_per_tick,
            execution_budget,
            input_stale_after: Duration::from_secs(5),
            faulted: false,
        })
    }

    /// Accepts typed values only for an explicit external input block.
    /// Input sequence, quality, Artifact and Generation are fenced before admission.
    pub fn set_external_input(
        &mut self,
        block_id: &str,
        signal: FbdSignal,
    ) -> Result<(), FbdExecutionError> {
        self.set_external_input_at(block_id, signal, Instant::now())
    }

    /// Configure the monotonic input freshness bound. Values outside the
    /// supported range are rejected instead of silently disabling freshness.
    pub fn set_input_stale_after(&mut self, timeout: Duration) -> Result<(), FbdExecutionError> {
        if timeout < Duration::from_millis(1) || timeout > Duration::from_secs(60) {
            return Err(FbdExecutionError::InvalidLimits);
        }
        self.input_stale_after = timeout;
        Ok(())
    }

    fn set_external_input_at(
        &mut self,
        block_id: &str,
        signal: FbdSignal,
        received_at: Instant,
    ) -> Result<(), FbdExecutionError> {
        if self.faulted {
            return Err(FbdExecutionError::RuntimeFaulted);
        }
        let block = self
            .blocks
            .get(block_id)
            .ok_or_else(|| FbdExecutionError::UnknownExternalInput(block_id.to_owned()))?;
        let expected_type = match block.descriptor.type_id.as_str() {
            "avic.io.bool_input" => 0,
            "avic.io.float64_input" => 1,
            _ => return Err(FbdExecutionError::UnknownExternalInput(block_id.to_owned())),
        };
        if !block.ports.contains("OUT") {
            return Err(FbdExecutionError::WrongExternalInputPort(
                block_id.to_owned(),
            ));
        }
        if signal.sequence == 0 {
            return Err(FbdExecutionError::InvalidSignalSequence);
        }
        if signal.generation != self.generation {
            return Err(FbdExecutionError::StaleGeneration {
                expected: self.generation,
                received: signal.generation,
            });
        }
        if signal.artifact_id != self.artifact_id {
            return Err(FbdExecutionError::WrongArtifact);
        }
        let valid_quality_value = match signal.quality {
            FbdQuality::Good | FbdQuality::Uncertain => signal.value.is_some(),
            FbdQuality::Bad | FbdQuality::CommLost => signal.value.is_none(),
        };
        if !valid_quality_value {
            return Err(FbdExecutionError::InvalidSignalQuality);
        }
        if let Some(value) = signal.value {
            match (expected_type, value) {
                (0, FbdValue::Bool(_)) => {}
                (1, FbdValue::F64(number)) if number.is_finite() => {}
                (1, FbdValue::F64(_)) => return Err(FbdExecutionError::InvalidNumericValue),
                _ => return Err(FbdExecutionError::InvalidSignalQuality),
            }
        }
        if let Some(current) = self.external_inputs.get(block_id) {
            if signal.sequence <= current.signal.sequence {
                return Err(FbdExecutionError::StaleInputSequence {
                    current: current.signal.sequence,
                    received: signal.sequence,
                });
            }
        }
        self.external_inputs.insert(
            block_id.to_owned(),
            ExternalInput {
                signal,
                received_at,
            },
        );
        Ok(())
    }

    fn input_signal(
        &self,
        block_id: &str,
        port_id: &str,
        outputs: &BTreeMap<(String, String), FbdSignal>,
    ) -> FbdSignal {
        let Some((source_block, source_port)) = self
            .incoming
            .get(&(block_id.to_owned(), port_id.to_owned()))
        else {
            return FbdSignal::unavailable(
                FbdQuality::Bad,
                self.tick_sequence,
                self.generation,
                &self.artifact_id,
            );
        };
        if let Some(signal) = outputs.get(&(source_block.clone(), source_port.clone())) {
            return signal.clone();
        }
        if let Some(signal) = self.delay_state.get(source_block) {
            return signal.clone();
        }
        FbdSignal::unavailable(
            FbdQuality::CommLost,
            self.tick_sequence,
            self.generation,
            &self.artifact_id,
        )
    }

    fn evaluate_block(
        &self,
        block_id: &str,
        type_id: &str,
        outputs: &BTreeMap<(String, String), FbdSignal>,
    ) -> FbdSignal {
        if type_id == "avic.io.bool_input" || type_id == "avic.io.float64_input" {
            return match self.external_inputs.get(block_id) {
                Some(input) if input.received_at.elapsed() <= self.input_stale_after => {
                    input.signal.clone()
                }
                Some(input) => FbdSignal::unavailable(
                    FbdQuality::CommLost,
                    input.signal.sequence,
                    self.generation,
                    &self.artifact_id,
                ),
                None => FbdSignal::unavailable(
                    FbdQuality::CommLost,
                    self.tick_sequence,
                    self.generation,
                    &self.artifact_id,
                ),
            };
        }

        let input_ports: &[&str] = match type_id {
            "avic.logic.and"
            | "avic.logic.or"
            | "avic.logic.xor"
            | "avic.math.add"
            | "avic.math.subtract"
            | "avic.math.multiply"
            | "avic.math.divide"
            | "avic.math.minimum"
            | "avic.math.maximum"
            | "avic.math.average"
            | "avic.compare.equal"
            | "avic.compare.not_equal"
            | "avic.compare.greater_than"
            | "avic.compare.greater_than_equal"
            | "avic.compare.less_than"
            | "avic.compare.less_than_equal" => &["A", "B"],
            "avic.logic.not" | "avic.math.absolute" => &["IN"],
            _ => {
                return FbdSignal::unavailable(
                    FbdQuality::Bad,
                    self.tick_sequence,
                    self.generation,
                    &self.artifact_id,
                )
            }
        };
        let inputs: Vec<FbdSignal> = input_ports
            .iter()
            .map(|port| self.input_signal(block_id, port, outputs))
            .collect();
        let quality = inputs
            .iter()
            .map(|signal| signal.quality)
            .max()
            .unwrap_or(FbdQuality::Bad);
        let source_timestamp_ns = inputs
            .iter()
            .filter_map(|signal| signal.source_timestamp_ns)
            .max();
        let unavailable = |quality| FbdSignal {
            value: None,
            quality,
            source_timestamp_ns,
            sequence: self.tick_sequence.saturating_add(1),
            generation: self.generation,
            artifact_id: self.artifact_id.clone(),
        };
        if matches!(quality, FbdQuality::Bad | FbdQuality::CommLost) {
            return unavailable(quality);
        }
        let Some(values) = inputs
            .iter()
            .map(|signal| signal.value)
            .collect::<Option<Vec<_>>>()
        else {
            return unavailable(if quality == FbdQuality::Good {
                FbdQuality::Bad
            } else {
                quality
            });
        };

        let value = match type_id {
            "avic.logic.and" => match values.as_slice() {
                [FbdValue::Bool(a), FbdValue::Bool(b)] => Some(FbdValue::Bool(*a && *b)),
                _ => None,
            },
            "avic.logic.or" => match values.as_slice() {
                [FbdValue::Bool(a), FbdValue::Bool(b)] => Some(FbdValue::Bool(*a || *b)),
                _ => None,
            },
            "avic.logic.xor" => match values.as_slice() {
                [FbdValue::Bool(a), FbdValue::Bool(b)] => Some(FbdValue::Bool(*a ^ *b)),
                _ => None,
            },
            "avic.logic.not" => match values.as_slice() {
                [FbdValue::Bool(value)] => Some(FbdValue::Bool(!*value)),
                _ => None,
            },
            "avic.math.add" | "avic.math.subtract" | "avic.math.multiply" | "avic.math.divide"
            | "avic.math.minimum" | "avic.math.maximum" | "avic.math.average" => {
                let (FbdValue::F64(a), FbdValue::F64(b)) = (values[0], values[1]) else {
                    return unavailable(FbdQuality::Bad);
                };
                if type_id == "avic.math.divide" && b == 0.0 {
                    return unavailable(FbdQuality::Bad);
                }
                let result = match type_id {
                    "avic.math.add" => a + b,
                    "avic.math.subtract" => a - b,
                    "avic.math.multiply" => a * b,
                    "avic.math.divide" => a / b,
                    "avic.math.minimum" => a.min(b),
                    "avic.math.maximum" => a.max(b),
                    "avic.math.average" => (a + b) / 2.0,
                    _ => return unavailable(FbdQuality::Bad),
                };
                if !result.is_finite() {
                    return unavailable(FbdQuality::Bad);
                }
                Some(FbdValue::F64(result))
            }
            "avic.math.absolute" => match values.as_slice() {
                [FbdValue::F64(value)] => {
                    let result = value.abs();
                    result.is_finite().then_some(FbdValue::F64(result))
                }
                _ => None,
            },
            "avic.compare.equal"
            | "avic.compare.not_equal"
            | "avic.compare.greater_than"
            | "avic.compare.greater_than_equal"
            | "avic.compare.less_than"
            | "avic.compare.less_than_equal" => {
                let (FbdValue::F64(a), FbdValue::F64(b)) = (values[0], values[1]) else {
                    return unavailable(FbdQuality::Bad);
                };
                let result = match type_id {
                    "avic.compare.equal" => a == b,
                    "avic.compare.not_equal" => a != b,
                    "avic.compare.greater_than" => a > b,
                    "avic.compare.greater_than_equal" => a >= b,
                    "avic.compare.less_than" => a < b,
                    "avic.compare.less_than_equal" => a <= b,
                    _ => return unavailable(FbdQuality::Bad),
                };
                Some(FbdValue::Bool(result))
            }
            _ => None,
        };
        let Some(value) = value else {
            return unavailable(FbdQuality::Bad);
        };
        FbdSignal {
            value: Some(value),
            quality,
            source_timestamp_ns,
            sequence: self.tick_sequence.saturating_add(1),
            generation: self.generation,
            artifact_id: self.artifact_id.clone(),
        }
    }

    pub fn tick(&mut self) -> Result<FbdTickResult, FbdExecutionError> {
        if self.faulted {
            return Err(FbdExecutionError::RuntimeFaulted);
        }
        if self.blocks.len() > self.max_blocks_per_tick {
            self.faulted = true;
            return Err(FbdExecutionError::TooManyBlocks);
        }
        let started = Instant::now();
        let mut evaluated = 0usize;
        let mut outputs = BTreeMap::new();

        // Stateful outputs are snapshots from the previous completed scan.
        for block_id in &self.stateful_blocks {
            let signal = self
                .delay_state
                .get(block_id)
                .cloned()
                .ok_or(FbdExecutionError::InvalidCombinationalOrder)?;
            outputs.insert((block_id.clone(), "OUT".to_owned()), signal);
        }

        for block_id in &self.combinational_order {
            evaluated += 1;
            if evaluated > self.max_blocks_per_tick || started.elapsed() > self.execution_budget {
                self.faulted = true;
                return Err(FbdExecutionError::ExecutionBudgetExceeded);
            }
            let block = self
                .blocks
                .get(block_id)
                .ok_or(FbdExecutionError::InvalidCombinationalOrder)?;
            if matches!(
                block.descriptor.type_id.as_str(),
                "avic.io.bool_output" | "avic.io.float64_output"
            ) {
                // Sink blocks execute after their upstream producers and do
                // not fabricate an internal OUT port.
                continue;
            }
            let signal = self.evaluate_block(block_id, &block.descriptor.type_id, &outputs);
            outputs.insert((block_id.clone(), "OUT".to_owned()), signal);
        }

        // Snapshot typed external outputs. This is not a physical command.
        let mut external_outputs = BTreeMap::new();
        for (block_id, block) in &self.blocks {
            if matches!(
                block.descriptor.type_id.as_str(),
                "avic.io.bool_output" | "avic.io.float64_output"
            ) {
                external_outputs.insert(
                    block_id.clone(),
                    self.input_signal(block_id, "IN", &outputs),
                );
            }
        }

        // Stage all DELAY inputs, then commit together only after a full scan.
        let mut next_delay_state = BTreeMap::new();
        for block_id in &self.stateful_blocks {
            evaluated += 1;
            if evaluated > self.max_blocks_per_tick || started.elapsed() > self.execution_budget {
                self.faulted = true;
                return Err(FbdExecutionError::ExecutionBudgetExceeded);
            }
            next_delay_state.insert(
                block_id.clone(),
                self.input_signal(block_id, "IN", &outputs),
            );
        }

        if started.elapsed() > self.execution_budget {
            self.faulted = true;
            return Err(FbdExecutionError::ExecutionBudgetExceeded);
        }
        let next_tick = self.tick_sequence.checked_add(1).ok_or_else(|| {
            self.faulted = true;
            FbdExecutionError::TickSequenceOverflow
        })?;
        self.tick_sequence = next_tick;
        self.delay_state = next_delay_state;

        Ok(FbdTickResult {
            tick_sequence: self.tick_sequence,
            generation: self.generation,
            artifact_id: self.artifact_id.clone(),
            outputs,
            external_outputs,
        })
    }

    pub fn has_external_input(&self, block_id: &str) -> bool {
        self.blocks.get(block_id).is_some_and(|block| {
            matches!(
                block.descriptor.type_id.as_str(),
                "avic.io.bool_input" | "avic.io.float64_input"
            ) && block.ports.contains("OUT")
        })
    }

    pub fn has_output_port(&self, block_id: &str, port_id: &str) -> bool {
        self.blocks
            .get(block_id)
            .is_some_and(|block| block.output_ports.contains(port_id))
    }

    /// Identifies a typed Station Runtime sink; does not grant command authority.
    pub fn has_external_output(&self, block_id: &str) -> bool {
        self.blocks.get(block_id).is_some_and(|block| {
            matches!(
                block.descriptor.type_id.as_str(),
                "avic.io.bool_output" | "avic.io.float64_output"
            ) && block.ports.contains("IN")
        })
    }

    pub fn artifact_id(&self) -> &str {
        &self.artifact_id
    }

    pub fn is_faulted(&self) -> bool {
        self.faulted
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use avic_engineering_core::{
        compile_graph, standard_logic_block_registry, FbdGraph, GraphBlock, GraphConnection,
    };

    fn block(id: &str, type_id: &str) -> GraphBlock {
        GraphBlock {
            id: id.into(),
            type_id: type_id.into(),
            type_version: 1,
        }
    }

    fn wire(
        id: &str,
        source: &str,
        source_port: &str,
        target: &str,
        target_port: &str,
    ) -> GraphConnection {
        GraphConnection {
            id: id.into(),
            source_block_id: source.into(),
            source_port_id: source_port.into(),
            target_block_id: target.into(),
            target_port_id: target_port.into(),
        }
    }

    fn engine(graph: FbdGraph, max_blocks: usize) -> FbdExecutionEngine {
        let registry = standard_logic_block_registry().unwrap();
        let ir = compile_graph(&registry, &graph).unwrap();
        FbdExecutionEngine::new(
            &registry,
            ir,
            7,
            "artifact-7",
            max_blocks,
            Duration::from_secs(1),
        )
        .unwrap()
    }

    #[test]
    fn f64_arithmetic_and_comparisons_execute_with_quality_and_generation_metadata() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("a", "avic.io.float64_input"),
                    block("b", "avic.io.float64_input"),
                    block("sum", "avic.math.add"),
                    block("greater", "avic.compare.greater_than"),
                ],
                connections: vec![
                    wire("w1", "a", "OUT", "sum", "A"),
                    wire("w2", "b", "OUT", "sum", "B"),
                    wire("w3", "a", "OUT", "greater", "A"),
                    wire("w4", "b", "OUT", "greater", "B"),
                ],
            },
            10,
        );
        engine
            .set_external_input("a", FbdSignal::good_f64(1.5, Some(100), 1, 7, "artifact-7"))
            .unwrap();
        engine
            .set_external_input(
                "b",
                FbdSignal::good_f64(2.25, Some(200), 1, 7, "artifact-7"),
            )
            .unwrap();

        let result = engine.tick().unwrap();
        let sum = &result.outputs[&("sum".into(), "OUT".into())];
        assert_eq!(sum.value, Some(FbdValue::F64(3.75)));
        assert_eq!(sum.quality, FbdQuality::Good);
        assert_eq!(sum.source_timestamp_ns, Some(200));
        assert_eq!(sum.generation, 7);
        assert_eq!(sum.artifact_id, "artifact-7");
        assert_eq!(
            result.outputs[&("greater".into(), "OUT".into())].value,
            Some(FbdValue::Bool(false))
        );
    }

    #[test]
    fn f64_division_by_zero_and_overflow_publish_bad_without_numeric_value() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("a", "avic.io.float64_input"),
                    block("b", "avic.io.float64_input"),
                    block("divide", "avic.math.divide"),
                    block("multiply", "avic.math.multiply"),
                ],
                connections: vec![
                    wire("w1", "a", "OUT", "divide", "A"),
                    wire("w2", "b", "OUT", "divide", "B"),
                    wire("w3", "a", "OUT", "multiply", "A"),
                    wire("w4", "a", "OUT", "multiply", "B"),
                ],
            },
            10,
        );
        engine
            .set_external_input("a", FbdSignal::good_f64(f64::MAX, None, 1, 7, "artifact-7"))
            .unwrap();
        engine
            .set_external_input("b", FbdSignal::good_f64(0.0, None, 1, 7, "artifact-7"))
            .unwrap();
        let result = engine.tick().unwrap();
        for block_id in ["divide", "multiply"] {
            let signal = &result.outputs[&(block_id.into(), "OUT".into())];
            assert_eq!(signal.value, None);
            assert_eq!(signal.quality, FbdQuality::Bad);
        }
    }

    #[test]
    fn f64_input_rejects_nan_and_infinity_and_type_mismatch() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![block("input", "avic.io.float64_input")],
                connections: vec![],
            },
            10,
        );
        assert_eq!(
            engine.set_external_input(
                "input",
                FbdSignal::good_f64(f64::NAN, None, 1, 7, "artifact-7"),
            ),
            Err(FbdExecutionError::InvalidNumericValue)
        );
        assert_eq!(
            engine.set_external_input(
                "input",
                FbdSignal::good_f64(f64::INFINITY, None, 1, 7, "artifact-7"),
            ),
            Err(FbdExecutionError::InvalidNumericValue)
        );
        assert_eq!(
            engine.set_external_input("input", FbdSignal::good(true, None, 1, 7, "artifact-7"),),
            Err(FbdExecutionError::InvalidSignalQuality)
        );
    }

    #[test]
    fn scan_scheduler_coalesces_late_periods_without_catch_up_bursts() {
        let start = Instant::now();
        let period = Duration::from_millis(10);
        let mut scheduler = FbdScanScheduler::new(period, start + period).unwrap();

        assert_eq!(
            scheduler.poll(start + Duration::from_millis(9)).unwrap(),
            FbdScheduleDecision {
                due: false,
                skipped_periods: 0
            }
        );
        assert_eq!(
            scheduler.poll(start + Duration::from_millis(45)).unwrap(),
            FbdScheduleDecision {
                due: true,
                skipped_periods: 3
            }
        );
        assert_eq!(
            scheduler.poll(start + Duration::from_millis(45)).unwrap(),
            FbdScheduleDecision {
                due: false,
                skipped_periods: 0
            }
        );
        assert_eq!(scheduler.next_deadline(), start + Duration::from_millis(50));
    }

    #[test]
    fn scan_scheduler_rejects_unbounded_or_zero_periods() {
        let now = Instant::now();
        assert_eq!(
            FbdScanScheduler::new(Duration::ZERO, now).err(),
            Some(FbdExecutionError::InvalidLimits)
        );
        assert_eq!(
            FbdScanScheduler::new(Duration::from_secs(61), now).err(),
            Some(FbdExecutionError::InvalidLimits)
        );
    }

    #[test]
    fn runtime_rejects_noncanonical_compiler_order() {
        let registry = standard_logic_block_registry().unwrap();
        let graph = FbdGraph {
            blocks: vec![
                block("input", "avic.io.bool_input"),
                block("not", "avic.logic.not"),
            ],
            connections: vec![wire("w1", "input", "OUT", "not", "IN")],
        };
        let mut ir = compile_graph(&registry, &graph).unwrap();
        ir.combinational_order.reverse();
        assert_eq!(
            FbdExecutionEngine::new(&registry, ir, 7, "artifact-7", 10, Duration::from_secs(1),)
                .err(),
            Some(FbdExecutionError::InvalidCompiledIr)
        );
    }

    #[test]
    fn boolean_logic_executes_inside_station_runtime_engine() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("input", "avic.io.bool_input"),
                    block("not", "avic.logic.not"),
                ],
                connections: vec![wire("w1", "input", "OUT", "not", "IN")],
            },
            10,
        );
        assert!(engine.has_output_port("not", "OUT"));
        engine
            .set_external_input(
                "input",
                FbdSignal::good(true, Some(100), 1, 7, "artifact-7"),
            )
            .unwrap();
        let result = engine.tick().unwrap();
        let output = &result.outputs[&("not".into(), "OUT".into())];
        assert_eq!(output.value, Some(FbdValue::Bool(false)));
        assert_eq!(output.quality, FbdQuality::Good);
        assert_eq!(result.tick_sequence, 1);
    }

    #[test]
    fn external_inputs_are_generation_artifact_and_sequence_fenced() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![block("input", "avic.io.bool_input")],
                connections: vec![],
            },
            10,
        );
        assert_eq!(
            engine.set_external_input("input", FbdSignal::good(true, None, 1, 6, "artifact-7"),),
            Err(FbdExecutionError::StaleGeneration {
                expected: 7,
                received: 6
            })
        );
        assert_eq!(
            engine.set_external_input("input", FbdSignal::good(true, None, 1, 7, "artifact-old"),),
            Err(FbdExecutionError::WrongArtifact)
        );
        engine
            .set_external_input("input", FbdSignal::good(true, None, 4, 7, "artifact-7"))
            .unwrap();
        assert_eq!(
            engine.set_external_input("input", FbdSignal::good(false, None, 4, 7, "artifact-7"),),
            Err(FbdExecutionError::StaleInputSequence {
                current: 4,
                received: 4
            })
        );
    }

    #[test]
    fn delay_exposes_previous_scan_and_commits_next_value_atomically() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("input", "avic.io.bool_input"),
                    block("delay", "avic.logic.delay"),
                    block("not", "avic.logic.not"),
                ],
                connections: vec![
                    wire("w1", "input", "OUT", "delay", "IN"),
                    wire("w2", "delay", "OUT", "not", "IN"),
                ],
            },
            10,
        );
        engine
            .set_external_input("input", FbdSignal::good(true, None, 1, 7, "artifact-7"))
            .unwrap();
        let first = engine.tick().unwrap();
        assert_eq!(
            first.outputs[&("delay".into(), "OUT".into())].quality,
            FbdQuality::CommLost
        );
        let second = engine.tick().unwrap();
        assert_eq!(
            second.outputs[&("delay".into(), "OUT".into())].value,
            Some(FbdValue::Bool(true))
        );
        assert_eq!(
            second.outputs[&("not".into(), "OUT".into())].value,
            Some(FbdValue::Bool(false))
        );
    }

    #[test]
    fn uncertain_quality_is_preserved_through_boolean_logic() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("input", "avic.io.bool_input"),
                    block("not", "avic.logic.not"),
                ],
                connections: vec![wire("w1", "input", "OUT", "not", "IN")],
            },
            10,
        );
        let mut signal = FbdSignal::good(true, None, 1, 7, "artifact-7");
        signal.quality = FbdQuality::Uncertain;
        engine.set_external_input("input", signal).unwrap();
        let result = engine.tick().unwrap();
        let output = &result.outputs[&("not".into(), "OUT".into())];
        assert_eq!(output.value, Some(FbdValue::Bool(false)));
        assert_eq!(output.quality, FbdQuality::Uncertain);
    }

    #[test]
    fn bad_or_comm_lost_input_never_produces_a_boolean_value() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("input", "avic.io.bool_input"),
                    block("not", "avic.logic.not"),
                ],
                connections: vec![wire("w1", "input", "OUT", "not", "IN")],
            },
            10,
        );
        let mut signal = FbdSignal::good(true, None, 1, 7, "artifact-7");
        signal.value = None;
        signal.quality = FbdQuality::CommLost;
        engine.set_external_input("input", signal).unwrap();
        let result = engine.tick().unwrap();
        let output = &result.outputs[&("not".into(), "OUT".into())];
        assert_eq!(output.value, None);
        assert_eq!(output.quality, FbdQuality::CommLost);
    }

    #[test]
    fn exceeding_scan_block_budget_faults_engine_closed() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("input", "avic.io.bool_input"),
                    block("not", "avic.logic.not"),
                ],
                connections: vec![wire("w1", "input", "OUT", "not", "IN")],
            },
            1,
        );
        assert_eq!(engine.tick(), Err(FbdExecutionError::TooManyBlocks));
        assert!(engine.is_faulted());
        assert_eq!(engine.tick(), Err(FbdExecutionError::RuntimeFaulted));
    }
    #[test]
    fn xor_block_executes_with_boolean_quality() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("a", "avic.io.bool_input"),
                    block("b", "avic.io.bool_input"),
                    block("xor", "avic.logic.xor"),
                ],
                connections: vec![
                    wire("w1", "a", "OUT", "xor", "A"),
                    wire("w2", "b", "OUT", "xor", "B"),
                ],
            },
            10,
        );
        engine
            .set_external_input("a", FbdSignal::good(true, None, 1, 7, "artifact-7"))
            .unwrap();
        engine
            .set_external_input("b", FbdSignal::good(false, None, 1, 7, "artifact-7"))
            .unwrap();
        let result = engine.tick().unwrap();
        let output = &result.outputs[&("xor".into(), "OUT".into())];
        assert_eq!(output.value, Some(FbdValue::Bool(true)));
        assert_eq!(output.quality, FbdQuality::Good);
    }

    #[test]
    fn numeric_comparison_family_handles_equal_boundaries() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("a", "avic.io.float64_input"),
                    block("b", "avic.io.float64_input"),
                    block("eq", "avic.compare.equal"),
                    block("ne", "avic.compare.not_equal"),
                    block("gt", "avic.compare.greater_than"),
                    block("ge", "avic.compare.greater_than_equal"),
                    block("lt", "avic.compare.less_than"),
                    block("le", "avic.compare.less_than_equal"),
                ],
                connections: vec![
                    wire("w1", "a", "OUT", "eq", "A"),
                    wire("w2", "b", "OUT", "eq", "B"),
                    wire("w3", "a", "OUT", "ne", "A"),
                    wire("w4", "b", "OUT", "ne", "B"),
                    wire("w5", "a", "OUT", "gt", "A"),
                    wire("w6", "b", "OUT", "gt", "B"),
                    wire("w7", "a", "OUT", "ge", "A"),
                    wire("w8", "b", "OUT", "ge", "B"),
                    wire("w9", "a", "OUT", "lt", "A"),
                    wire("w10", "b", "OUT", "lt", "B"),
                    wire("w11", "a", "OUT", "le", "A"),
                    wire("w12", "b", "OUT", "le", "B"),
                ],
            },
            20,
        );
        engine
            .set_external_input("a", FbdSignal::good_f64(4.0, None, 1, 7, "artifact-7"))
            .unwrap();
        engine
            .set_external_input("b", FbdSignal::good_f64(4.0, None, 1, 7, "artifact-7"))
            .unwrap();
        let result = engine.tick().unwrap();
        let value = |id: &str| result.outputs[&(id.into(), "OUT".into())].value;
        assert_eq!(value("eq"), Some(FbdValue::Bool(true)));
        assert_eq!(value("ne"), Some(FbdValue::Bool(false)));
        assert_eq!(value("gt"), Some(FbdValue::Bool(false)));
        assert_eq!(value("ge"), Some(FbdValue::Bool(true)));
        assert_eq!(value("lt"), Some(FbdValue::Bool(false)));
        assert_eq!(value("le"), Some(FbdValue::Bool(true)));
    }

    #[test]
    fn typed_external_output_exposes_good_value_as_runtime_intent() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("source", "avic.io.float64_input"),
                    block("scale", "avic.math.multiply"),
                    block("output", "avic.io.float64_output"),
                ],
                connections: vec![
                    wire("w1", "source", "OUT", "scale", "A"),
                    wire("w2", "source", "OUT", "scale", "B"),
                    wire("w3", "scale", "OUT", "output", "IN"),
                ],
            },
            10,
        );
        engine
            .set_external_input(
                "source",
                FbdSignal::good_f64(3.0, Some(123), 1, 7, "artifact-7"),
            )
            .unwrap();
        assert!(engine.has_external_output("output"));
        let result = engine.tick().unwrap();
        let signal = &result.external_outputs["output"];
        assert_eq!(signal.value, Some(FbdValue::F64(9.0)));
        assert_eq!(signal.quality, FbdQuality::Good);
        assert_eq!(signal.generation, 7);
        assert_eq!(signal.artifact_id, "artifact-7");
        assert!(!result
            .outputs
            .contains_key(&("output".into(), "OUT".into())));
    }

    #[test]
    fn external_output_preserves_comm_lost_without_fabricating_a_value() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("source", "avic.io.float64_input"),
                    block("output", "avic.io.float64_output"),
                ],
                connections: vec![wire("w1", "source", "OUT", "output", "IN")],
            },
            10,
        );
        let result = engine.tick().unwrap();
        let signal = &result.external_outputs["output"];
        assert_eq!(signal.value, None);
        assert_eq!(signal.quality, FbdQuality::CommLost);
    }

    #[test]
    fn stale_external_input_is_demoted_to_comm_lost_without_reusing_value() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("source", "avic.io.float64_input"),
                    block("abs", "avic.math.absolute"),
                ],
                connections: vec![wire("w1", "source", "OUT", "abs", "IN")],
            },
            10,
        );
        engine
            .set_external_input_at(
                "source",
                FbdSignal::good_f64(42.0, Some(123), 1, 7, "artifact-7"),
                Instant::now() - Duration::from_secs(6),
            )
            .unwrap();
        let result = engine.tick().unwrap();
        let signal = &result.outputs[&("abs".into(), "OUT".into())];
        assert_eq!(signal.value, None);
        assert_eq!(signal.quality, FbdQuality::CommLost);
    }

    #[test]
    fn input_freshness_timeout_rejects_zero_and_excessive_values() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![],
                connections: vec![],
            },
            10,
        );
        assert_eq!(
            engine.set_input_stale_after(Duration::ZERO),
            Err(FbdExecutionError::InvalidLimits)
        );
        assert_eq!(
            engine.set_input_stale_after(Duration::from_secs(61)),
            Err(FbdExecutionError::InvalidLimits)
        );
        assert!(engine
            .set_input_stale_after(Duration::from_millis(250))
            .is_ok());
    }

    #[test]
    fn numeric_minimum_maximum_average_and_absolute_execute() {
        let mut engine = engine(
            FbdGraph {
                blocks: vec![
                    block("a", "avic.io.float64_input"),
                    block("b", "avic.io.float64_input"),
                    block("min", "avic.math.minimum"),
                    block("max", "avic.math.maximum"),
                    block("avg", "avic.math.average"),
                    block("abs", "avic.math.absolute"),
                ],
                connections: vec![
                    wire("w1", "a", "OUT", "min", "A"),
                    wire("w2", "b", "OUT", "min", "B"),
                    wire("w3", "a", "OUT", "max", "A"),
                    wire("w4", "b", "OUT", "max", "B"),
                    wire("w5", "a", "OUT", "avg", "A"),
                    wire("w6", "b", "OUT", "avg", "B"),
                    wire("w7", "a", "OUT", "abs", "IN"),
                ],
            },
            20,
        );
        engine
            .set_external_input("a", FbdSignal::good_f64(-4.0, None, 1, 7, "artifact-7"))
            .unwrap();
        engine
            .set_external_input("b", FbdSignal::good_f64(10.0, None, 1, 7, "artifact-7"))
            .unwrap();
        let result = engine.tick().unwrap();
        let value = |id: &str| result.outputs[&(id.into(), "OUT".into())].value;
        assert_eq!(value("min"), Some(FbdValue::F64(-4.0)));
        assert_eq!(value("max"), Some(FbdValue::F64(10.0)));
        assert_eq!(value("avg"), Some(FbdValue::F64(3.0)));
        assert_eq!(value("abs"), Some(FbdValue::F64(4.0)));
    }
}
