//! Niagara BModbusNetwork/BModbusDevice communication diagnostics.
//!
//! The Java components expose independent network framing counters and
//! per-device transaction counters through spy/status properties. Keep those
//! scopes separate: one malformed frame on a shared serial/TCP network must
//! not be charged to an arbitrary child device.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetworkCommunicationCounters {
    pub crc_errors: u64,
    pub lrc_errors: u64,
    pub transaction_id_errors: u64,
    pub partial_rx_messages: u64,
}

impl NetworkCommunicationCounters {
    pub fn record_crc_error(&mut self) {
        self.crc_errors = self.crc_errors.saturating_add(1);
    }

    pub fn record_lrc_error(&mut self) {
        self.lrc_errors = self.lrc_errors.saturating_add(1);
    }

    pub fn record_transaction_id_error(&mut self) {
        self.transaction_id_errors = self.transaction_id_errors.saturating_add(1);
    }

    pub fn record_partial_rx_message(&mut self) {
        self.partial_rx_messages = self.partial_rx_messages.saturating_add(1);
    }

    pub const fn total_errors(self) -> u64 {
        self.crc_errors
            .saturating_add(self.lrc_errors)
            .saturating_add(self.transaction_id_errors)
    }
}

/// Per-device counters corresponding to BModbusDevice's public totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeviceCommunicationCounters {
    pub requests: u64,
    pub timeouts: u64,
    pub crc_errors: u64,
    pub lrc_errors: u64,
    pub transaction_id_errors: u64,
}

impl DeviceCommunicationCounters {
    pub fn record_request(&mut self) {
        self.record_requests(1);
    }

    pub fn record_requests(&mut self, count: u64) {
        self.requests = self.requests.saturating_add(count);
    }

    pub fn record_timeout(&mut self) {
        self.timeouts = self.timeouts.saturating_add(1);
    }

    pub fn record_crc_error(&mut self) { self.crc_errors = self.crc_errors.saturating_add(1); }
    pub fn record_lrc_error(&mut self) { self.lrc_errors = self.lrc_errors.saturating_add(1); }
    pub fn record_transaction_id_error(&mut self) { self.transaction_id_errors = self.transaction_id_errors.saturating_add(1); }

    pub const fn total_errors(self) -> u64 {
        self.crc_errors.saturating_add(self.lrc_errors).saturating_add(self.transaction_id_errors)
    }

    /// Names mirror BModbusDevice's Java spy getters.
    pub const fn spy_snapshot(self) -> DeviceSpySnapshot {
        DeviceSpySnapshot {
            total_messages: self.requests,
            total_crc_errors: self.crc_errors,
            total_lrc_errors: self.lrc_errors,
            total_transaction_id_errors: self.transaction_id_errors,
            total_timeouts: self.timeouts,
        }
    }
}

/// Stable read-only field names matching BModbusDevice.spy()/getTotal*().\n#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]\npub struct DeviceSpySnapshot {\n    pub total_messages: u64,\n    pub total_crc_errors: u64,\n    pub total_lrc_errors: u64,\n    pub total_transaction_id_errors: u64,\n    pub total_timeouts: u64,\n}\n\n/// Stable read-only field names matching BModbusNetwork.spy()/getTotal*().\n#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]\npub struct NetworkSpySnapshot {\n    pub total_crc_errors: u64,\n    pub total_lrc_errors: u64,\n    pub total_transaction_id_errors: u64,\n    pub partial_rx_messages: u64,\n}\n\nimpl NetworkCommunicationCounters {\n    pub const fn spy_snapshot(self) -> NetworkSpySnapshot {\n        NetworkSpySnapshot {\n            total_crc_errors: self.crc_errors,\n            total_lrc_errors: self.lrc_errors,\n            total_transaction_id_errors: self.transaction_id_errors,\n            partial_rx_messages: self.partial_rx_messages,\n        }\n    }\n}\n\n/// Combined read-only diagnostics snapshot suitable for Station spy/status
/// serialization. Network counters are not copied into each device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModbusCommunicationDiagnostics {
    pub network: NetworkCommunicationCounters,
    pub device: DeviceCommunicationCounters,
}

impl ModbusCommunicationDiagnostics {
    pub fn record_request(&mut self) {
        self.device.record_request();
    }

    pub fn record_timeout(&mut self) {
        self.device.record_timeout();
    }

    pub const fn total_device_messages(self) -> u64 {
        self.device.requests
    }

    pub const fn total_device_timeouts(self) -> u64 {
        self.device.timeouts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_and_device_counters_keep_distinct_scopes() {
        let mut stats = ModbusCommunicationDiagnostics::default();
        stats.record_request();
        stats.record_timeout();
        stats.network.record_crc_error();
        stats.network.record_lrc_error();
        stats.network.record_transaction_id_error();
        stats.network.record_partial_rx_message();

        assert_eq!(stats.total_device_messages(), 1);
        assert_eq!(stats.total_device_timeouts(), 1);
        assert_eq!(stats.network.total_errors(), 3);
        assert_eq!(stats.network.partial_rx_messages, 1);\n        assert_eq!(stats.network.spy_snapshot().partial_rx_messages, 1);\n        assert_eq!(stats.device.spy_snapshot().total_messages, 1);
    }

    #[test]
    fn counters_saturate_instead_of_wrapping() {
        let mut stats = ModbusCommunicationDiagnostics {
            network: NetworkCommunicationCounters {
                crc_errors: u64::MAX,
                ..NetworkCommunicationCounters::default()
            },
            device: DeviceCommunicationCounters {
                requests: u64::MAX,
                ..DeviceCommunicationCounters::default()
            },
        };
        stats.network.record_crc_error();
        stats.record_request();
        assert_eq!(stats.network.crc_errors, u64::MAX);
        assert_eq!(stats.device.requests, u64::MAX);
    }
}

#[cfg(test)]
mod spy_tests {
    use super::*;

    #[test]
    fn java_spy_getter_names_are_preserved_in_read_only_snapshots() {
        let mut device = DeviceCommunicationCounters::default();
        device.record_request();
        device.record_timeout();
        device.record_crc_error();
        device.record_lrc_error();
        device.record_transaction_id_error();
        assert_eq!(device.spy_snapshot(), DeviceSpySnapshot {
            total_messages: 1,
            total_crc_errors: 1,
            total_lrc_errors: 1,
            total_transaction_id_errors: 1,
            total_timeouts: 1,
        });

        let mut network = NetworkCommunicationCounters::default();
        network.record_crc_error();
        network.record_lrc_error();
        network.record_transaction_id_error();
        network.record_partial_rx_message();
        assert_eq!(network.spy_snapshot(), NetworkSpySnapshot {
            total_crc_errors: 1,
            total_lrc_errors: 1,
            total_transaction_id_errors: 1,
            partial_rx_messages: 1,
        });
    }
}
