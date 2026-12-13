use super::*;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FramingMode {
    JsonLine,
    ContentLength,
}

pub(super) enum ReadFrameOutcome {
    Eof,
    Message(Value, FramingMode),
    ParseError(String, FramingMode),
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<(String, bool)>> {
    let mut buf = Vec::new();
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() && !exceeded {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=nl_pos];
            if !exceeded && buf.len() + chunk.len() <= max_bytes {
                buf.extend_from_slice(chunk);
            } else {
                exceeded = true;
            }
            reader.consume(nl_pos + 1);
            break;
        } else {
            let len = available.len();
            if !exceeded && buf.len() + len <= max_bytes {
                buf.extend_from_slice(available);
            } else {
                exceeded = true;
            }
            reader.consume(len);
        }
    }
    Ok(Some((String::from_utf8_lossy(&buf).into_owned(), exceeded)))
}

pub(super) fn read_next_message<R: BufRead>(reader: &mut R) -> Result<ReadFrameOutcome> {
    loop {
        let Some((line, exceeded)) = read_bounded_line(reader, MCP_MAX_LINE_BYTES)? else {
            return Ok(ReadFrameOutcome::Eof);
        };
        if exceeded {
            return Ok(ReadFrameOutcome::ParseError(
                format!(
                    "Line exceeds maximum allowed size ({} bytes)",
                    MCP_MAX_MESSAGE_BYTES
                ),
                FramingMode::JsonLine,
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.to_ascii_lowercase().starts_with("content-length:") {
            let len_str = trimmed["content-length:".len()..].trim();
            let content_len: usize = match len_str.parse() {
                Ok(v) => v,
                Err(e) => {
                    return Ok(ReadFrameOutcome::ParseError(
                        format!("Invalid Content-Length header: {}", e),
                        FramingMode::ContentLength,
                    ));
                }
            };

            // Consume remaining HTTP-style headers until blank line
            loop {
                match read_bounded_line(reader, 16 * 1024)? {
                    None => break,
                    Some((hdr, _)) if hdr.trim().is_empty() => break,
                    Some(_) => {}
                }
            }

            if content_len > MCP_MAX_MESSAGE_BYTES {
                return Ok(ReadFrameOutcome::ParseError(
                    format!(
                        "Content-Length {} exceeds maximum allowed size ({} bytes)",
                        content_len, MCP_MAX_MESSAGE_BYTES
                    ),
                    FramingMode::ContentLength,
                ));
            }

            let mut buf = vec![0_u8; content_len];
            if let Err(e) = reader.read_exact(&mut buf) {
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    return Ok(ReadFrameOutcome::Eof);
                }
                return Ok(ReadFrameOutcome::ParseError(
                    format!("Failed to read framed body: {}", e),
                    FramingMode::ContentLength,
                ));
            }
            return match serde_json::from_slice::<Value>(&buf) {
                Ok(val) => Ok(ReadFrameOutcome::Message(val, FramingMode::ContentLength)),
                Err(e) => Ok(ReadFrameOutcome::ParseError(
                    e.to_string(),
                    FramingMode::ContentLength,
                )),
            };
        }

        return match serde_json::from_str::<Value>(trimmed) {
            Ok(val) => Ok(ReadFrameOutcome::Message(val, FramingMode::JsonLine)),
            Err(e) => Ok(ReadFrameOutcome::ParseError(
                e.to_string(),
                FramingMode::JsonLine,
            )),
        };
    }
}

pub(super) fn write_message<W: Write>(
    writer: &mut W,
    msg: &Value,
    framing: FramingMode,
) -> Result<()> {
    let serialized = serde_json::to_string(msg)?;
    match framing {
        FramingMode::JsonLine => {
            writer.write_all(serialized.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        FramingMode::ContentLength => {
            write!(
                writer,
                "Content-Length: {}\r\n\r\n{}",
                serialized.len(),
                serialized
            )?;
        }
    }
    writer.flush()?;
    Ok(())
}
