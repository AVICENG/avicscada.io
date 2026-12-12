//! Test-only protocol peer used by Runtime Host/Supervisor integration tests.
//! It speaks the same framed avic.driver.ipc v1 lifecycle contract as native Workers.

use serde_json::{json, Value};
use std::io::{self, Read, Write};

fn read_frame(reader: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    let mut count = 0usize;
    while count < 4 {
        match reader.read(&mut header[count..])? {
            0 if count == 0 => return Ok(None),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated header",
                ))
            }
            read => count += read,
        }
    }
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame length",
        ));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

fn write_frame(writer: &mut impl Write, value: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    writer.write_all(&(body.len() as u32).to_be_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let mut outbound_sequence = 0u64;
    let args = std::env::args().collect::<Vec<_>>();
    let delay_exit = args.iter().any(|arg| arg == "--delay-exit-75ms");
    let duplicate_stop_ack = args.iter().any(|arg| arg == "--duplicate-stop-ack");
    // Supervisor clears the inherited environment and forwards only an explicit
    // allowlist. Keep this test-only behavior selected by a trusted WorkerSpec arg.
    let silent_before_ready_arg = args.iter().any(|arg| arg == "--silent-before-ready");
    // Fault-injection mode: accept INITIALIZE but deliberately withhold READY.
    // Keep the IPC reader alive so Supervisor can still deliver STOP v1 and
    // receive its authenticated stop_ack during staged-start rollback.
    let silent_before_ready = silent_before_ready_arg
        || std::env::var("AVIC_TEST_WORKER_MODE").is_ok_and(|mode| mode == "silent_before_ready");

    while let Some(frame) = read_frame(&mut input)? {
        let request: Value = serde_json::from_slice(&frame)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if request.get("contract").and_then(Value::as_str) != Some("avic.driver.ipc")
            || request.get("version").and_then(Value::as_u64) != Some(1)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported IPC contract",
            ));
        }
        let operation = request.get("kind").and_then(Value::as_str).unwrap_or("");
        if operation == "initialize" && silent_before_ready {
            // No READY frame is emitted. Continue reading the control stream;
            // the normal STOP v1 branch below remains fully operational.
            continue;
        }
        let payload = match operation {
            "initialize" => json!({
                "driver_id":request["payload"]["driver_id"],
                "package_version":"test-fixture-1.0",
                "ipc_contract_version":"1.0",
                "capabilities":["test.lifecycle"]
            }),
            "configure" => json!({}),
            "start" => json!({"state":"RUNNING"}),
            "heartbeat" => json!({
                "heartbeat_version":1,
                "nonce":request.get("payload").and_then(|v|v.get("nonce")).and_then(Value::as_str).unwrap_or("")
            }),
            "read" => json!({
                "transport_ok": true,
                "result": {"values": [215, 650]}
            }),
            "stop"
                if request["payload"]["stop_version"].as_u64() == Some(1)
                    && request["payload"]["lifecycle_attempt_id"]
                        .as_str()
                        .is_some() =>
            {
                json!({
                    "stop_version":1,
                    "lifecycle_attempt_id":request["payload"]["lifecycle_attempt_id"]
                })
            }
            "stop" => json!({"code":"invalid_stop"}),
            "shutdown" => json!({}),
            _ => json!({"code":"unsupported_operation"}),
        };
        let kind = match operation {
            "initialize" => "ready",
            "configure" => "configured",
            "start" => "status",
            "stop"
                if payload.get("stop_version").and_then(Value::as_u64) == Some(1)
                    && payload
                        .get("lifecycle_attempt_id")
                        .and_then(Value::as_str)
                        .is_some() =>
            {
                "stop_ack"
            }
            "stop" => "error",
            "heartbeat" => "heartbeat_ack",
            "read" => "read_result",
            "shutdown" => "shutdown_ack",
            _ => "error",
        };
        outbound_sequence += 1;
        let response = json!({
            "contract":"avic.driver.ipc",
            "version":1,
            "message_id":format!("00000000-0000-4000-8000-{outbound_sequence:012x}"),
            "kind":kind,
            "installation_id":request["installation_id"],
            "project_id":request["project_id"],
            "station_id":request["station_id"],
            "driver_instance_id":request["driver_instance_id"],
            "worker_id":request["worker_id"],
            "generation":request["generation"],
            "sequence":outbound_sequence,
            "sent_at":"2026-11-30T10:00:00.000Z",
            "correlation_id":request["message_id"],
            "payload":payload
        });
        write_frame(&mut output, &response)?;
        if operation == "stop" && kind == "stop_ack" && duplicate_stop_ack {
            // Deliberately send the duplicate after the first ACK has already
            // reached the Supervisor; its post-ACK drain must remain active.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let mut duplicate = response.clone();
            outbound_sequence += 1;
            duplicate["message_id"] =
                json!(format!("00000000-0000-4000-8000-{outbound_sequence:012x}"));
            duplicate["sequence"] = json!(outbound_sequence);
            write_frame(&mut output, &duplicate)?;
        }
        if operation == "shutdown" {
            break;
        }
    }
    if delay_exit {
        std::thread::sleep(std::time::Duration::from_millis(75));
    }
    Ok(())
}
