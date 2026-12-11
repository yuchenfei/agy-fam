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
    Some(match number {
        0 => return None,
        246 => "MODEL_GOOGLE_GEMINI_2_5_PRO".into(),
        281 => "MODEL_CLAUDE_4_SONNET".into(),
        282 => "MODEL_CLAUDE_4_SONNET_THINKING".into(),
        290 => "MODEL_CLAUDE_4_OPUS".into(),
        291 => "MODEL_CLAUDE_4_OPUS_THINKING".into(),
        312 => "MODEL_GOOGLE_GEMINI_2_5_FLASH".into(),
        313 => "MODEL_GOOGLE_GEMINI_2_5_FLASH_THINKING".into(),
        327 => "MODEL_GOOGLE_GEMINI_FOR_GOOGLE_2_5_PRO".into(),
        329 => "MODEL_GOOGLE_GEMINI_2_5_FLASH_THINKING_TOOLS".into(),
        330 => "MODEL_GOOGLE_GEMINI_2_5_FLASH_LITE".into(),
        332 => "MODEL_GOOGLE_GEMINI_2_5_FLASH_IMAGE_PREVIEW".into(),
        333 => "MODEL_CLAUDE_4_5_SONNET".into(),
        334 => "MODEL_CLAUDE_4_5_SONNET_THINKING".into(),
        340 => "MODEL_CLAUDE_4_5_HAIKU".into(),
        341 => "MODEL_CLAUDE_4_5_HAIKU_THINKING".into(),
        342 => "MODEL_OPENAI_GPT_OSS_120B_MEDIUM".into(),
        235 => "MODEL_CHAT_20706".into(),
        269 => "MODEL_CHAT_23310".into(),
        1000..100000 => format!("MODEL_PLACEHOLDER_M{}", number - 1000),
        _ => format!("MODEL_ENUM_{number}"),
    })
}

#[derive(Default)]
pub(super) struct Usage {
    pub model: Option<String>,
    pub counts: Counts,
    pub has_thinking: bool,
}

pub(super) fn usage(bytes: &[u8]) -> Option<Usage> {
    let mut usage = Usage::default();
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
                _ => continue,
            };
            *count = i64::try_from(value).ok()?;
        }
    }
    if usage.counts.tokens().into_iter().all(|count| count == 0) {
        return None;
    }
    usage.counts.requests = 1;
    Some(usage)
}
