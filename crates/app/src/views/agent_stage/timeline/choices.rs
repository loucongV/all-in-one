
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChoiceOption {
    pub number: usize,
    pub label: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChoiceQuestion {
    pub prompt: String,
    pub options: Vec<ChoiceOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InteractiveChoicePrompt {
    pub preamble: String,
    pub questions: Vec<ChoiceQuestion>,
}

struct RawChoiceBlock {
    start_line: usize,
    end_line: usize,
    options: Vec<ChoiceOption>,
    has_bracket_style: bool,
    has_recommended: bool,
}

/// Detects single- or multi-question numbered multiple-choice prompts emitted by agents
/// (including `agy --acp`'s `ask_question` format: `- [1] (Recommended) ...`, `- [2] ...`,
/// `• [1] ...`, `1. ...`).
pub(crate) fn parse_interactive_choices(text: &str) -> Option<InteractiveChoicePrompt> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 2 {
        return None;
    }

    // Trim trailing blank lines.
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if end < 2 {
        return None;
    }

    // Forward scan collecting every contiguous sequential `1..=N` option block.
    let mut blocks: Vec<RawChoiceBlock> = Vec::new();
    let mut i = 0;
    while i < end {
        let trimmed = lines[i].trim();
        if let Some((1, first_rest, first_bracket)) = parse_choice_line(trimmed) {
            let start_line = i;
            let mut options: Vec<ChoiceOption> = Vec::new();
            let mut has_bracket_style = first_bracket;
            let mut has_recommended = false;
            let mut cur_num: usize = 1;
            let mut cur_text = first_rest.to_owned();
            let mut cont_lines = 0usize;
            let mut last_opt_line = i;
            i += 1;

            while i < end {
                let t = lines[i].trim();
                if t.is_empty() {
                    // Allow a single blank line inside a loose Markdown list ONLY when the next
                    // non-empty line continues the sequential numbering (`cur_num + 1`).
                    let mut look = i + 1;
                    while look < end && lines[look].trim().is_empty() {
                        look += 1;
                    }
                    if look < end
                        && let Some((next_num, _, _)) = parse_choice_line(lines[look].trim())
                        && next_num == cur_num + 1
                    {
                        i = look;
                        continue;
                    }
                    break;
                }

                if let Some((num, rest, is_bracket)) = parse_choice_line(t) {
                    if num == cur_num + 1 && options.len() < 8 {
                        let (label, rec) = strip_recommended_tag(&cur_text);
                        if label.is_empty() {
                            options.clear();
                            break;
                        }
                        has_recommended |= rec;
                        options.push(ChoiceOption {
                            number: cur_num,
                            label,
                            recommended: rec,
                        });
                        has_bracket_style |= is_bracket;
                        cur_num = num;
                        cur_text = rest.to_owned();
                        cont_lines = 0;
                        last_opt_line = i;
                        i += 1;
                        continue;
                    }
                    break;
                }

                // Wrapped continuation line inside the current option (never swallow a question
                // heading ending with `?`/`？` or a line immediately preceding `[1]`).
                let next_starts_new_block = (i + 1..end)
                    .find(|&k| !lines[k].trim().is_empty())
                    .and_then(|k| parse_choice_line(lines[k].trim()))
                    .is_some_and(|(n, _, _)| n == 1);
                if cont_lines < 2
                    && !t.ends_with('?')
                    && !t.ends_with('？')
                    && !next_starts_new_block
                {
                    cur_text.push(' ');
                    cur_text.push_str(t);
                    cont_lines += 1;
                    last_opt_line = i;
                    i += 1;
                    continue;
                }
                break;
            }

            let (label, rec) = strip_recommended_tag(&cur_text);
            if !label.is_empty() {
                has_recommended |= rec;
                options.push(ChoiceOption {
                    number: cur_num,
                    label,
                    recommended: rec,
                });
            }

            if options.len() >= 2 && options.len() <= 8 {
                blocks.push(RawChoiceBlock {
                    start_line,
                    end_line: last_opt_line + 1,
                    options,
                    has_bracket_style,
                    has_recommended,
                });
                i = last_opt_line + 1;
                continue;
            }
        }
        i += 1;
    }

    // Must have at least one valid choice block, and the last block must reach the end of
    // non-empty content so numbered lists embedded mid-report are never hijacked.
    let last_end = blocks.last()?.end_line;
    if last_end < end {
        return None;
    }

    let mut preamble = String::new();
    let mut questions = Vec::with_capacity(blocks.len());
    let mut prev_end = 0usize;

    for (idx, block) in blocks.into_iter().enumerate() {
        let header_slice = &lines[prev_end..block.start_line];
        let (block_preamble, prompt) = if idx == 0 {
            split_preamble_and_question(header_slice)
        } else {
            (String::new(), header_slice.join("\n").trim().to_owned())
        };
        if idx == 0 {
            preamble = block_preamble;
        }
        if prompt.is_empty() {
            return None;
        }

        // For plain `1. ...` lists (without `[1]` brackets or `(Recommended)`), require explicit
        // choice cues so ordinary numbered reports stay plain Markdown.
        let cue_source = if idx == 0 && !preamble.is_empty() {
            format!("{preamble}\n{prompt}")
        } else {
            prompt.clone()
        };
        let asks_choice = cue_source.contains('？')
            || cue_source.contains('?')
            || cue_source.contains("请确认")
            || cue_source.contains("请选择")
            || cue_source.contains("选 Other")
            || cue_source.contains("希望")
            || cue_source.contains("哪一种")
            || cue_source.contains("哪个");

        if !block.has_bracket_style && !block.has_recommended && !asks_choice {
            return None;
        }

        questions.push(ChoiceQuestion {
            prompt,
            options: block.options,
        });
        prev_end = block.end_line;
    }

    if questions.is_empty() {
        return None;
    }

    Some(InteractiveChoicePrompt {
        preamble,
        questions,
    })
}

/// Splits leading lines before the first option block into `(optional_preamble, question_prompt)`.
fn split_preamble_and_question(lines: &[&str]) -> (String, String) {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if end == 0 {
        return (String::new(), String::new());
    }
    let mut q_start = end;
    while q_start > 0 && !lines[q_start - 1].trim().is_empty() {
        q_start -= 1;
    }
    let prompt = lines[q_start..end].join("\n").trim().to_owned();
    let preamble = lines[..q_start].join("\n").trim().to_owned();
    (preamble, prompt)
}

fn parse_choice_line(trimmed: &str) -> Option<(usize, &str, bool)> {
    // Strip optional Markdown bullet prefix (`- `, `* `, `• `).
    let s = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("• "))
        .unwrap_or(trimmed)
        .trim_start();

    // Bracket style: `[1] ...` (exact `agy --acp` ask_question output)
    if let Some(after_open) = s.strip_prefix('[')
        && let Some((num_str, rest)) = after_open.split_once(']')
        && let Ok(num) = num_str.trim().parse::<usize>()
    {
        let body = rest.trim();
        if !body.is_empty() {
            return Some((num, body, true));
        }
    }

    // Plain numbered style: `1. ...` or `1) ...`
    let digit_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digit_len > 0 && digit_len <= 2 {
        let num = s[..digit_len].parse::<usize>().ok()?;
        let rest = &s[digit_len..];
        if let Some(body) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            let body = body.trim();
            if !body.is_empty() {
                return Some((num, body, false));
            }
        }
    }

    None
}

fn strip_recommended_tag(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    for tag in [
        "(Recommended)",
        "（Recommended）",
        "(推荐)",
        "（推荐）",
        "[Recommended]",
        "[推荐]",
    ] {
        if let Some(rest) = trimmed.strip_prefix(tag) {
            return (rest.trim().to_owned(), true);
        }
        if let Some(rest) = trimmed.strip_suffix(tag) {
            return (rest.trim().to_owned(), true);
        }
    }
    (trimmed.to_owned(), false)
}
