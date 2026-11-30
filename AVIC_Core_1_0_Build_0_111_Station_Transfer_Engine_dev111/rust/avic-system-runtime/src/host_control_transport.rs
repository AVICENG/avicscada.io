//! Bounded framing primitives for the local Runtime Host control plane.
//!
//! This wire format is intentionally separate from C Worker IPC v1:
//! four-byte big-endian length + UTF-8 JSON, capped at 64 KiB.

use std::io::{self, Read, Write};

pub const HOST_CONTROL_MAX_FRAME_BYTES: usize = 64 * 1024;

/// Read one Host Control v1 body.
///
/// Returns Ok(None) only when the peer closes cleanly before sending any
/// header byte. Partial headers/bodies are protocol truncation errors. The
/// advertised length is validated before allocating the body buffer.
pub fn read_host_control_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(1) => break,
            Ok(_) => unreachable!("a one-byte read cannot return more than one byte"),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }

    reader.read_exact(&mut header[1..]).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated Host Control frame header",
            )
        } else {
            error
        }
    })?;

    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > HOST_CONTROL_MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Host Control frame length is outside allowed bounds",
        ));
    }

    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated Host Control frame body",
            )
        } else {
            error
        }
    })?;
    std::str::from_utf8(&body).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Host Control frame body is not UTF-8",
        )
    })?;
    Ok(Some(body))
}

/// Write one Host Control v1 frame. The caller owns flushing and transport
/// deadlines. If a partial write fails, the caller must close the stream;
/// retrying on the same stream would desynchronize the frame boundary.
pub fn write_host_control_frame<W: Write>(writer: &mut W, body: &[u8]) -> io::Result<()> {
    if body.is_empty()
        || body.len() > HOST_CONTROL_MAX_FRAME_BYTES
        || body.len() > u32::MAX as usize
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Host Control frame length is outside allowed bounds",
        ));
    }
    std::str::from_utf8(body).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Host Control frame body is not UTF-8",
        )
    })?;
    writer.write_all(&(body.len() as u32).to_be_bytes())?;
    writer.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn encoded(body: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        write_host_control_frame(&mut frame, body).unwrap();
        frame
    }

    struct FragmentedReader {
        inner: Cursor<Vec<u8>>,
        max_chunk: usize,
        interrupt_once: bool,
    }

    impl Read for FragmentedReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.interrupt_once {
                self.interrupt_once = false;
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            let limit = buffer.len().min(self.max_chunk);
            self.inner.read(&mut buffer[..limit])
        }
    }

    struct FragmentedWriter {
        bytes: Vec<u8>,
        max_chunk: usize,
    }

    impl Write for FragmentedWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let count = buffer.len().min(self.max_chunk);
            self.bytes.extend_from_slice(&buffer[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn round_trips_utf8_json_with_big_endian_length() {
        let body = r#"{"message":"Привет","ok":true}"#.as_bytes();
        let frame = encoded(body);
        assert_eq!(&frame[..4], &(body.len() as u32).to_be_bytes());
        assert_eq!(
            read_host_control_frame(&mut Cursor::new(frame)).unwrap(),
            Some(body.to_vec())
        );
    }

    #[test]
    fn reads_fragmented_stream_and_retries_interrupted_read() {
        let body = r#"{"op":"ping"}"#.as_bytes();
        let mut reader = FragmentedReader {
            inner: Cursor::new(encoded(body)),
            max_chunk: 1,
            interrupt_once: true,
        };
        assert_eq!(
            read_host_control_frame(&mut reader).unwrap(),
            Some(body.to_vec())
        );
    }

    #[test]
    fn writes_complete_frame_when_writer_accepts_only_small_chunks() {
        let body = r#"{"op":"ping"}"#.as_bytes();
        let mut writer = FragmentedWriter {
            bytes: Vec::new(),
            max_chunk: 1,
        };
        write_host_control_frame(&mut writer, body).unwrap();
        assert_eq!(
            read_host_control_frame(&mut Cursor::new(writer.bytes)).unwrap(),
            Some(body.to_vec())
        );
    }

    #[test]
    fn clean_eof_before_header_is_not_a_protocol_error() {
        assert_eq!(
            read_host_control_frame(&mut Cursor::new(Vec::<u8>::new())).unwrap(),
            None
        );
    }

    #[test]
    fn rejects_zero_and_oversized_lengths_before_body_read() {
        for length in [0, (HOST_CONTROL_MAX_FRAME_BYTES + 1) as u32, u32::MAX] {
            assert_eq!(
                read_host_control_frame(&mut Cursor::new(length.to_be_bytes()))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn rejects_truncated_header_and_body() {
        assert_eq!(
            read_host_control_frame(&mut Cursor::new(vec![0, 0]))
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read_host_control_frame(&mut Cursor::new(vec![0, 0, 0, 3, b'a']))
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn rejects_non_utf8_body_on_read_and_write() {
        let frame = vec![0, 0, 0, 1, 0xff];
        assert_eq!(
            read_host_control_frame(&mut Cursor::new(frame))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        let mut output = Vec::new();
        assert_eq!(
            write_host_control_frame(&mut output, &[0xff])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn rejects_empty_and_oversized_write_bodies() {
        let mut output = Vec::new();
        assert_eq!(
            write_host_control_frame(&mut output, &[])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            write_host_control_frame(&mut output, &vec![b'x'; HOST_CONTROL_MAX_FRAME_BYTES + 1])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(output.is_empty());
    }
}
