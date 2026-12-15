use super::Counts;

#[derive(Clone, Copy)]
pub(super) enum Wire<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn varint(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(input: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (value, rest) = input.split_at_checked(length)?;
    *input = rest;
    Some(value)
}

pub(super) fn fields(mut input: &[u8]) -> Option<Vec<(u64, Wire<'_>)>> {
    let mut items = Vec::new();
    while !input.is_empty() {
        let tag = varint(&mut input)?;
        let field = tag >> 3;
        if field == 0 || field >= (1 << 29) {
            return None;
        }
        let value = match tag & 7 {
            0 => Wire::Number(varint(&mut input)?),
            1 => {
                take(&mut input, 8)?;
                Wire::Fixed
            }
            2 => {
                let len = usize::try_from(varint(&mut input)?).ok()?;
                Wire::Bytes(take(&mut input, len)?)
            }
            5 => {
                take(&mut input, 4)?;
                Wire::Fixed
            }
            _ => return None,
        };
        items.push((field, value));
    }
    Some(items)
}

pub(super) fn packed_indices(mut bytes: &[u8]) -> Option<Vec<i64>> {
    let mut indices = Vec::new();
    while !bytes.is_empty() {
        indices.push(i64::try_from(varint(&mut bytes)?).ok()?);
    }
    Some(indices)
}

pub(super) fn text(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    (!text.is_empty()).then(|| text.into())
}

pub(super) fn model(value: Wire<'_>) -> Option<String> {
    let number = match value {
        Wire::Bytes(bytes) => return text(bytes),
        Wire::Number(number) => number,
        Wire::Fixed => return None,
    };
    Some(
        match number {
            0 => return None,
            235 => "MODEL_CHAT_20706",
            246 => "gemini-2.5-pro",
            269 => "MODEL_CHAT_23310",
            281 | 282 => "claude-sonnet-4",
            290 | 291 => "claude-opus-4",
            312 => "gemini-2.5-flash",
            313 | 329 => "gemini-2.5-flash-thinking",
            327 => "MODEL_GOOGLE_GEMINI_FOR_GOOGLE_2_5_PRO",
            330 => "gemini-2.5-flash-lite",
            332 => "MODEL_GOOGLE_GEMINI_2_5_FLASH_IMAGE_PREVIEW",
            333 | 334 => "claude-sonnet-4-5",
            340 | 341 => "claude-haiku-4-5",
            342 => "gpt-oss-120b-medium",
            1016 | 1036 | 1037 => "gemini-3.1-pro",
            1018 | 1047 | 1084 => "gemini-3-flash-preview",
            1020 => "gemini-3.5-flash-medium",
            1021 => "gemini-3.1-flash-image",
            1026 => "claude-opus-4-6",
            1035 => "claude-sonnet-4-6",
            1050 => "gemini-3.1-flash-lite",
            1071 => "gemini-3.6-flash-high",
            1072 => "gemini-3.6-flash-medium",
            1073 => "gemini-3.6-flash-low",
            1132 | 1133 => "gemini-3.5-flash-high",
            1187 => "gemini-3.5-flash-extra-low",
            1196 | 1266 => "gemini-3.6-flash",
            1298 => "gemini-3.7-flash-high",
            1299 => "gemini-3.7-flash-medium",
            1300 => "gemini-3.7-flash-low",
            1301 => "gemini-3.7-flash-tiered",
            1318 => "gemini-3.8-flash-high",
            1319 => "gemini-3.8-flash-medium",
            1320 => "gemini-3.8-flash-low",
            1322 => "gemini-3.8-flash-tiered",
            1400..=1402 => "claude-opus-5-5",
            1403..=1405 => "claude-sonnet-5-5",
            1416..=1419 | 1421 => "gemini-4-argon",
            1427 | 1437 | 1438 => "gemini-4-carbon",
            1525..=1531 => "gemini-4-hydrogen",
            1532..=1536 => "gemini-4-neon",
            1537 => "gemini-pro-orchestrator-neon",
            1667 => "gemini-pro-orchestrator",
            1669 => "gemini-4-hydrogen-orchestrator",
            1681 => "gemini-pro-orchestrator-argon",
            1000..100000 => return Some(format!("MODEL_PLACEHOLDER_M{}", number - 1000)),
            _ => return Some(format!("MODEL_ENUM_{number}")),
        }
        .into(),
    )
}

#[derive(Default)]
pub(super) struct Usage {
    pub model: Option<String>,
    pub counts: Counts,
    pub has_thinking: bool,
}

pub(super) fn usage(bytes: &[u8]) -> Option<Usage> {
    let mut usage = Usage::default();
    let mut response = 0;
    for (field, value) in fields(bytes)? {
        if field == 1 {
            usage.model = model(value);
        }
        if let Wire::Number(value) = value {
            let count = match field {
                2 => &mut usage.counts.input,
                3 => &mut usage.counts.output,
                5 => &mut usage.counts.cached,
                9 => {
                    usage.has_thinking = true;
                    &mut usage.counts.thinking
                }
                10 => &mut response,
                _ => continue,
            };
            *count = i64::try_from(value).ok()?;
        }
    }
    usage.counts.output = usage
        .counts
        .output
        .max(usage.counts.thinking.checked_add(response)?);
    usage.counts.thinking = usage.counts.thinking.min(usage.counts.output);
    if usage.counts.tokens().into_iter().all(|count| count == 0) {
        return None;
    }
    usage.counts.requests = 1;
    Some(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_recent_model_ids() {
        for (id, expected) in [
            (1026, "claude-opus-4-6"),
            (1084, "gemini-3-flash-preview"),
            (1322, "gemini-3.8-flash-tiered"),
            (1400, "claude-opus-5-5"),
            (1401, "claude-opus-5-5"),
            (1402, "claude-opus-5-5"),
            (1403, "claude-sonnet-5-5"),
            (1404, "claude-sonnet-5-5"),
            (1405, "claude-sonnet-5-5"),
            (1416, "gemini-4-argon"),
            (1417, "gemini-4-argon"),
            (1419, "gemini-4-argon"),
            (1421, "gemini-4-argon"),
            (1427, "gemini-4-carbon"),
            (1437, "gemini-4-carbon"),
            (1438, "gemini-4-carbon"),
            (1525, "gemini-4-hydrogen"),
            (1530, "gemini-4-hydrogen"),
            (1531, "gemini-4-hydrogen"),
            (1532, "gemini-4-neon"),
            (1534, "gemini-4-neon"),
            (1536, "gemini-4-neon"),
            (1681, "gemini-pro-orchestrator-argon"),
        ] {
            assert_eq!(model(Wire::Number(id)).as_deref(), Some(expected));
        }
    }

    #[test]
    fn output_covers_response_and_thinking_without_counting_either_twice() {
        for (total, thinking, response, expected) in [(12, 5, 7, 12), (7, 5, 7, 12), (0, 5, 0, 5)] {
            let usage = usage(&[24, total, 72, thinking, 80, response]).unwrap();
            assert_eq!(usage.counts.output, expected);
            assert_eq!(usage.counts.thinking, i64::from(thinking));
        }
    }
}
