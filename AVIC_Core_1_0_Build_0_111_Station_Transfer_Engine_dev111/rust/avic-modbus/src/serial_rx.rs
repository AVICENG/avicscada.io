//! Niagara ModbusAsyncRxDriver receive framing state machine.
//!
//! Ported from the ModbusAsyncRxDriver bytecode: ASCII starts at ':', ends at
//! LF; RTU starts at the configured first byte and uses the response length
//! supplied by the request path. RTU sniffer mode captures a fixed byte count.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialDataMode {
    Ascii,
    Rtu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReceiveState {
    WaitingForFrameStart,
    ReadingData,
}

/// Exact property defaults from BModbusAsyncNetwork's static initializer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncSerialNetworkConfig {
    pub inter_message_delay_ms: u64,
    pub max_rx_inter_character_delay_ms: u64,
    pub min_rx_frame_end_ms: u64,
    pub rx_priority: bool,
    pub data_mode: SerialDataMode,
    pub sniffer_mode: bool,
    pub rtu_sniffer_buffer_size: usize,
}

impl Default for AsyncSerialNetworkConfig {
    fn default() -> Self {
        Self {
            inter_message_delay_ms: 0,
            max_rx_inter_character_delay_ms: 50,
            min_rx_frame_end_ms: 20,
            rx_priority: false,
            data_mode: SerialDataMode::Rtu,
            sniffer_mode: false,
            rtu_sniffer_buffer_size: 8,
        }
    }
}

impl AsyncSerialNetworkConfig {
    pub fn receiver_config(&self, frame_start: u8) -> SerialRxConfig {
        SerialRxConfig {
            mode: self.data_mode,
            frame_start,
            sniffer_mode: self.sniffer_mode,
            sniffer_buffer_size: self.rtu_sniffer_buffer_size,
            max_inter_character_delay_ms: self.max_rx_inter_character_delay_ms,
            min_frame_end_ms: self.min_rx_frame_end_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialRxConfig {
    pub mode: SerialDataMode,
    pub frame_start: u8,
    pub sniffer_mode: bool,
    pub sniffer_buffer_size: usize,
    pub max_inter_character_delay_ms: u64,
    pub min_frame_end_ms: u64,
}

impl Default for SerialRxConfig {
    fn default() -> Self {
        Self {
            mode: SerialDataMode::Rtu,
            frame_start: 1,
            sniffer_mode: false,
            sniffer_buffer_size: 8,
            max_inter_character_delay_ms: 50,
            min_frame_end_ms: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialRxError {
    ReceiveStillInProgress { remaining_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialRx {
    config: SerialRxConfig,
    state: ReceiveState,
    response_size: Option<i32>,
    received_count: usize,
    sniffer_remaining: i32,
    buffer: Vec<u8>,
    last_character_tick_ms: Option<u64>,
    partial_messages: u64,
}

impl SerialRx {
    pub fn new(config: SerialRxConfig) -> Self {
        Self {
            config,
            state: ReceiveState::WaitingForFrameStart,
            response_size: None,
            received_count: 0,
            sniffer_remaining: 0,
            buffer: Vec::new(),
            last_character_tick_ms: None,
            partial_messages: 0,
        }
    }

    /// Set the expected RTU response length before the corresponding request.
    pub fn set_response_size(&mut self, size: usize) {
        self.response_size = Some(i32::try_from(size).unwrap_or(i32::MAX));
    }

    /// Prepare the receiver exactly as ModbusAsyncTxDriver.writeMessage:
    /// set expected response length, then wait for minRxFrameEnd quiet time
    /// before changing frameStart and transmitting.
    pub fn prepare_request(
        &mut self, frame_start: u8, response_size: usize, now_ms: u64,
    ) -> Result<(), SerialRxError> {
        if self.is_rx_in_process(now_ms) {
            let elapsed = self.last_character_tick_ms.map_or(0, |last| now_ms.saturating_sub(last));
            return Err(SerialRxError::ReceiveStillInProgress {
                remaining_ms: self.config.min_frame_end_ms.saturating_sub(elapsed),
            });
        }
        self.set_response_size(response_size);
        self.set_frame_start(frame_start);
        Ok(())
    }

    pub fn prepare_exception_status(
        &mut self, request: crate::exception_status::ExceptionStatusRequest, now_ms: u64,
    ) -> Result<(), SerialRxError> {
        self.prepare_request(request.unit_id, request.rtu_response_size(), now_ms)
    }

    /// Mirrors ModbusAsyncRxDriver.setFrameStart(): reset the receive frame.
    pub fn set_frame_start(&mut self, frame_start: u8) {
        self.config.frame_start = frame_start;
        self.reset_frame();
    }

    /// Feed one received serial byte. tick_ms must be monotonic.
    pub fn feed_byte(&mut self, byte: u8, tick_ms: u64) -> Option<Vec<u8>> {
        self.last_character_tick_ms = Some(tick_ms);

        if self.config.mode == SerialDataMode::Rtu && self.config.sniffer_mode {
            if self.sniffer_remaining == 0 {
                self.sniffer_remaining = i32::try_from(self.config.sniffer_buffer_size).unwrap_or(i32::MAX);
            }
            self.buffer.push(byte);
            self.sniffer_remaining -= 1;
            if self.sniffer_remaining == 0 && !self.buffer.is_empty() {
                return Some(self.take_frame());
            }
            return None;
        }

        match self.config.mode {
            SerialDataMode::Ascii => self.feed_ascii(byte),
            SerialDataMode::Rtu => self.feed_rtu(byte),
        }
    }

    fn feed_ascii(&mut self, byte: u8) -> Option<Vec<u8>> {
        match self.state {
            ReceiveState::WaitingForFrameStart => {
                if byte == b':' {
                    self.state = ReceiveState::ReadingData;
                    self.received_count = 1;
                    self.buffer.clear();
                    self.buffer.push(byte);
                }
            }
            ReceiveState::ReadingData => {
                // A new colon discards the partial ASCII frame and starts again.
                if byte == b':' {
                    self.buffer.clear();
                    self.received_count = 0;
                }
                self.buffer.push(byte);
                self.received_count += 1;
                if byte == b'\n' {
                    return Some(self.take_frame());
                }
            }
        }
        None
    }

    fn feed_rtu(&mut self, byte: u8) -> Option<Vec<u8>> {
        if self.state == ReceiveState::WaitingForFrameStart {
            if byte != self.config.frame_start {
                return None;
            }
            self.state = ReceiveState::ReadingData;
        }

        self.buffer.push(byte);
        if self.received_count == 1 && byte > 0x7f {
            self.response_size = Some(4);
        }
        self.received_count += 1;

        if let Some(remaining) = self.response_size.as_mut() {
            *remaining -= 1;
            if *remaining == 0 {
                return Some(self.take_frame());
            }
        }
        None
    }

    /// Mirrors the receiver's EOF/inter-character timeout path.
    pub fn on_idle(&mut self, tick_ms: u64) -> bool {
        let Some(last_tick) = self.last_character_tick_ms else {
            return false;
        };
        let elapsed = tick_ms.saturating_sub(last_tick);
        let mut threshold = self.config.max_inter_character_delay_ms;
        if threshold == 0 {
            return false;
        }
        if self.config.mode == SerialDataMode::Ascii {
            threshold = 1_000;
        }
        if self.received_count == 0 || elapsed <= threshold {
            return false;
        }

        self.partial_messages = self.partial_messages.saturating_add(1);
        // Niagara resets rxCharTicks to the timeout-detection tick before
        // returning to IDLE; minRxFrameEnd is measured from this point.
        self.last_character_tick_ms = Some(tick_ms);
        self.reset_frame();
        true
    }

    /// Mirrors ModbusAsyncRxDriver.isRxInProcess().
    pub fn is_rx_in_process(&self, tick_ms: u64) -> bool {
        self.last_character_tick_ms
            .is_some_and(|last| tick_ms.saturating_sub(last) < self.config.min_frame_end_ms)
    }

    pub fn partial_message_count(&self) -> u64 {
        self.partial_messages
    }

    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    fn take_frame(&mut self) -> Vec<u8> {
        let frame = std::mem::take(&mut self.buffer);
        self.reset_frame();
        frame
    }

    fn reset_frame(&mut self) {
        self.state = ReceiveState::WaitingForFrameStart;
        self.received_count = 0;
        self.sniffer_remaining = 0;
        self.buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn async_network_defaults_match_niagara_static_initializer() {
        let config = AsyncSerialNetworkConfig::default();
        assert_eq!(config.inter_message_delay_ms, 0);
        assert_eq!(config.max_rx_inter_character_delay_ms, 50);
        assert_eq!(config.min_rx_frame_end_ms, 20);
        assert!(!config.rx_priority);
        assert_eq!(config.data_mode, SerialDataMode::Rtu);
        assert!(!config.sniffer_mode);
        assert_eq!(config.rtu_sniffer_buffer_size, 8);
    }

    #[test]
    fn async_network_settings_project_to_receive_engine() {
        let config = AsyncSerialNetworkConfig {
            data_mode: SerialDataMode::Ascii,
            sniffer_mode: true,
            rtu_sniffer_buffer_size: 16,
            ..AsyncSerialNetworkConfig::default()
        };
        let rx = config.receiver_config(b':');
        assert_eq!(rx.mode, SerialDataMode::Ascii);
        assert!(rx.sniffer_mode);
        assert_eq!(rx.sniffer_buffer_size, 16);
        assert_eq!(rx.frame_start, b':');
    }

    #[test]
    fn rtu_waits_for_frame_start_and_expected_response_length() {
        let mut rx = SerialRx::new(SerialRxConfig {
            mode: SerialDataMode::Rtu,
            frame_start: 7,
            ..SerialRxConfig::default()
        });
        rx.set_response_size(5);
        assert_eq!(rx.feed_byte(1, 0), None);
        assert_eq!(rx.feed_byte(7, 1), None);
        assert_eq!(rx.feed_byte(3, 2), None);
        assert_eq!(rx.feed_byte(2, 3), None);
        assert_eq!(rx.feed_byte(0xaa, 4), None);
        assert_eq!(rx.feed_byte(0xbb, 5), Some(vec![7, 3, 2, 0xaa, 0xbb]));
    }

    #[test]
    fn rtu_exception_response_uses_four_byte_frame() {
        let mut rx = SerialRx::new(SerialRxConfig::default());
        rx.set_response_size(9);
        assert_eq!(rx.feed_byte(1, 0), None);
        assert_eq!(rx.feed_byte(0x83, 1), None);
        assert_eq!(rx.feed_byte(2, 2), None);
        assert_eq!(rx.feed_byte(0x34, 3), None);
        assert_eq!(rx.feed_byte(0x12, 4), Some(vec![1, 0x83, 2, 0x34, 0x12]));
    }

    #[test]
    fn ascii_starts_at_colon_and_ends_at_line_feed() {
        let mut rx = SerialRx::new(SerialRxConfig {
            mode: SerialDataMode::Ascii,
            ..SerialRxConfig::default()
        });
        assert_eq!(rx.feed_byte(b'x', 0), None);
        assert_eq!(rx.feed_byte(b':', 1), None);
        assert_eq!(rx.feed_byte(b'0', 2), None);
        assert_eq!(rx.feed_byte(b'1', 3), None);
        assert_eq!(rx.feed_byte(b'\r', 4), None);
        assert_eq!(rx.feed_byte(b'\n', 5), Some(b":01\r\n".to_vec()));
    }

    #[test]
    fn ascii_new_colon_restarts_a_partial_frame() {
        let mut rx = SerialRx::new(SerialRxConfig {
            mode: SerialDataMode::Ascii,
            ..SerialRxConfig::default()
        });
        rx.feed_byte(b':', 0);
        rx.feed_byte(b'0', 1);
        rx.feed_byte(b'1', 2);
        rx.feed_byte(b':', 3);
        rx.feed_byte(b'F', 4);
        assert_eq!(rx.feed_byte(b'\n', 5), Some(b":F\n".to_vec()));
    }

    #[test]
    fn sniffer_captures_configured_fixed_length() {
        let mut rx = SerialRx::new(SerialRxConfig {
            mode: SerialDataMode::Rtu,
            sniffer_mode: true,
            sniffer_buffer_size: 3,
            ..SerialRxConfig::default()
        });
        assert_eq!(rx.feed_byte(0xaa, 0), None);
        assert_eq!(rx.feed_byte(0xbb, 1), None);
        assert_eq!(rx.feed_byte(0xcc, 2), Some(vec![0xaa, 0xbb, 0xcc]));
    }

    #[test]
    fn inter_character_timeout_discards_partial_rtu_frame() {
        let mut rx = SerialRx::new(SerialRxConfig {
            mode: SerialDataMode::Rtu,
            max_inter_character_delay_ms: 50,
            ..SerialRxConfig::default()
        });
        rx.set_response_size(8);
        rx.feed_byte(1, 10);
        rx.feed_byte(3, 11);
        assert!(!rx.on_idle(61));
        assert!(rx.on_idle(62));
        assert_eq!(rx.partial_message_count(), 1);
        assert_eq!(rx.buffered_len(), 0);
    }

    #[test]
    fn zero_inter_character_delay_disables_partial_timeout() {
        let mut rx = SerialRx::new(SerialRxConfig {
            max_inter_character_delay_ms: 0,
            ..SerialRxConfig::default()
        });
        rx.feed_byte(1, 0);
        assert!(!rx.on_idle(10_000));
        assert_eq!(rx.partial_message_count(), 0);
    }

    #[test]
    fn receive_quiet_window_uses_min_frame_end() {
        let mut rx = SerialRx::new(SerialRxConfig {
            min_frame_end_ms: 20,
            ..SerialRxConfig::default()
        });
        rx.feed_byte(1, 100);
        assert!(rx.is_rx_in_process(119));
        assert!(!rx.is_rx_in_process(120));
    }
}
