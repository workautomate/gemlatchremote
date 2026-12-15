//! Post-redaction framework-aware test/build log compaction.
//!
//! Distills verbose `cargo`, `pytest`, `go test`, `tsc`/`npm`/`vitest`/`jest`, and generic
//! CLI/JSON output into high-signal summaries while strictly respecting `max_chars` and
//! never slicing inside `[REDACTED...]` markers.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;

pub const DEFAULT_COMPACT_CHARS: usize = 4_000;
pub const MIN_COMPACT_CHARS: usize = 300;
pub const MAX_COMPACT_CHARS: usize = 16_000;

#[derive(Debug, Clone, PartialEq)]
pub struct CompactResult {
    pub compacted: bool,
    pub summary: String,
    pub original_chars: usize,
    pub compacted_chars: usize,
    pub saved_pct: f64,
    pub framework: &'static str,
}

fn redacted_marker_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[REDACTED(?::[^\]\r\n]+)?\]").expect("valid redacted regex"))
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn byte_index_of_char(s: &str, char_pos: usize) -> usize {
    s.char_indices()
        .nth(char_pos)
        .map_or(s.len(), |(idx, _)| idx)
}

/// Trim `text` from the start to <= `max_chars` chars without slicing inside `[REDACTED...]`.
fn safe_trim_head(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text.to_owned();
    }
    let mut cut = byte_index_of_char(text, max_chars);
    let win_start = floor_char_boundary(text, cut.saturating_sub(64));
    let win_end = ceil_char_boundary(text, (cut + 64).min(text.len()));
    for m in redacted_marker_re().find_iter(&text[win_start..win_end]) {
        let abs_start = win_start + m.start();
        let abs_end = win_start + m.end();
        if abs_start < cut && cut < abs_end {
            cut = abs_start;
            break;
        }
    }
    text[..cut].to_owned()
}

/// Trim `text` from the end to <= `max_chars` chars without slicing inside `[REDACTED...]`.
fn safe_trim_tail(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text.to_owned();
    }
    let skip_chars = total_chars - max_chars;
    let mut start = byte_index_of_char(text, skip_chars);
    let win_start = floor_char_boundary(text, start.saturating_sub(64));
    let win_end = ceil_char_boundary(text, (start + 64).min(text.len()));
    for m in redacted_marker_re().find_iter(&text[win_start..win_end]) {
        let abs_start = win_start + m.start();
        let abs_end = win_start + m.end();
        if abs_start < start && start < abs_end {
            start = abs_end;
            break;
        }
    }
    text[start..].to_owned()
}

fn cap_line(line: &str, limit: usize) -> String {
    if limit == 0 || line.is_empty() {
        return String::new();
    }
    if line.chars().count() <= limit {
        return line.to_owned();
    }
    let suffix = "... [line compacted]";
    let suffix_chars = suffix.chars().count();
    if limit <= suffix_chars + 8 {
        let short_suf = "...";
        if limit <= short_suf.len() {
            return safe_trim_head(line, limit);
        }
        let head = safe_trim_head(line, limit - short_suf.len());
        return if head.is_empty() {
            safe_trim_head(line, limit)
        } else {
            format!("{head}{short_suf}")
        };
    }
    let head = safe_trim_head(line, limit - suffix_chars);
    if head.is_empty() {
        safe_trim_head(line, limit)
    } else {
        format!("{head}{suffix}")
    }
}

fn split_single_line_bounded(line: &str, max_chars: usize) -> String {
    if max_chars == 0 || line.is_empty() {
        return String::new();
    }
    let len = line.chars().count();
    if len <= max_chars {
        return line.to_owned();
    }
    let digits = len.to_string().len();
    let worst_marker_len = if max_chars >= 200 {
        digits + 24 // " ... [999 chars omitted] ... "
    } else if max_chars >= 60 {
        digits + 18 // " ... [999 omitted] ... "
    } else {
        5 // " ... "
    };
    if worst_marker_len + 8 >= max_chars {
        return safe_trim_tail(line, max_chars);
    }
    let avail = max_chars - worst_marker_len;
    let head_budget = ((avail as f64) * 0.45).max(1.0) as usize;
    let tail_budget = avail.saturating_sub(head_budget);
    let head_part = safe_trim_head(line, head_budget);
    let tail_part = safe_trim_tail(line, tail_budget);
    let omitted = len.saturating_sub(head_part.chars().count() + tail_part.chars().count());
    if omitted == 0 {
        return safe_trim_head(line, max_chars);
    }
    let marker = if max_chars >= 200 {
        format!(" ... [{omitted} chars omitted] ... ")
    } else if max_chars >= 60 {
        format!(" ... [{omitted} omitted] ... ")
    } else {
        " ... ".to_owned()
    };
    let out = format!("{head_part}{marker}{tail_part}");
    if out.chars().count() > max_chars {
        safe_trim_tail(line, max_chars)
    } else {
        out
    }
}

fn join_head_tail_bounded(
    lines: &[&str],
    max_chars: usize,
    head_ratio: f64,
    max_head_lines: Option<usize>,
    max_tail_lines: Option<usize>,
    marker_hint: &str,
) -> String {
    if lines.is_empty() || max_chars == 0 {
        return String::new();
    }
    if lines.len() == 1 {
        return split_single_line_bounded(lines[0], max_chars)
            .trim()
            .to_owned();
    }

    let line_cap_triggered = match (max_head_lines, max_tail_lines) {
        (Some(h), Some(t)) => lines.len() > h + t,
        _ => false,
    };
    if !line_cap_triggered {
        let full = lines.join("\n").trim().to_owned();
        if full.chars().count() <= max_chars {
            return full;
        }
    }

    let n = lines.len();
    let max_digits = n.to_string().len();
    let make_marker = |omitted: usize| -> String {
        if max_chars >= 400 && !marker_hint.is_empty() {
            format!("... [{omitted} middle lines omitted{marker_hint}] ...")
        } else if max_chars >= 120 {
            format!("... [{omitted} lines omitted] ...")
        } else {
            "... [compacted]".to_owned()
        }
    };
    let worst_omitted = "9".repeat(max_digits).parse::<usize>().unwrap_or(n);
    let worst_marker = make_marker(worst_omitted);
    let marker_reserve = worst_marker.chars().count() + 2;
    if max_chars <= marker_reserve + 20 {
        return cap_line(lines[n - 1], max_chars).trim().to_owned();
    }
    let avail = max_chars - marker_reserve;
    let clamped_ratio = head_ratio.clamp(0.0, 0.55);
    let mut head_budget = ((avail as f64) * clamped_ratio) as usize;
    let tail_budget = avail - head_budget;

    let mut tail_rev: Vec<String> = Vec::new();
    let mut tail_used = 0usize;
    let tail_limit = max_tail_lines.unwrap_or(n);
    let min_tail_i = if n >= 2 && head_budget >= 20 && max_head_lines != Some(0) {
        1
    } else {
        0
    };
    let mut tail_start_idx = n;
    let per_line_tail_cap = 600.min(40.max(tail_budget / 2));

    for i in (min_tail_i..n).rev() {
        if tail_rev.len() >= tail_limit {
            break;
        }
        let sep = usize::from(!tail_rev.is_empty());
        let rem_tail = tail_budget.saturating_sub(tail_used + sep);
        if rem_tail == 0 {
            break;
        }
        let ln = if tail_rev.is_empty() {
            let cap_last = if n > 2 && tail_limit > 1 && tail_budget >= 200 {
                tail_budget.min(per_line_tail_cap)
            } else {
                tail_budget
            };
            let first = cap_line(lines[i], rem_tail.min(cap_last));
            if first.is_empty() {
                safe_trim_tail(lines[i], rem_tail)
            } else {
                first
            }
        } else {
            let capped = cap_line(lines[i], per_line_tail_cap);
            if capped.chars().count() > rem_tail {
                break;
            }
            capped
        };
        if !ln.is_empty() {
            tail_used += ln.chars().count() + sep;
            tail_rev.push(ln);
            tail_start_idx = i;
        }
    }

    // Spill unused tail budget to head.
    head_budget += tail_budget.saturating_sub(tail_used);

    let mut head_kept: Vec<String> = Vec::new();
    let mut head_used = 0usize;
    let head_limit = max_head_lines.unwrap_or(tail_start_idx);
    let per_line_head_cap = 500.min(40.max(head_budget / 2));
    let mut head_end_idx = 0usize;

    for (i, raw) in lines.iter().enumerate().take(tail_start_idx) {
        if head_kept.len() >= head_limit {
            break;
        }
        let sep = usize::from(!head_kept.is_empty());
        let rem_head = head_budget.saturating_sub(head_used + sep);
        if rem_head == 0 {
            break;
        }
        let capped = cap_line(raw, per_line_head_cap);
        if capped.chars().count() > rem_head {
            if head_kept.is_empty() && rem_head >= 16 {
                let first = cap_line(raw, rem_head);
                if !first.is_empty() {
                    head_kept.push(first);
                    head_end_idx = i + 1;
                }
            }
            break;
        }
        head_used += capped.chars().count() + sep;
        head_kept.push(capped);
        head_end_idx = i + 1;
    }

    tail_rev.reverse();
    let omitted = tail_start_idx.saturating_sub(head_end_idx);

    let mut parts: Vec<String> = Vec::new();
    if !head_kept.is_empty() {
        parts.push(head_kept.join("\n"));
    }
    if omitted > 0 {
        parts.push(make_marker(omitted));
    }
    if !tail_rev.is_empty() {
        parts.push(tail_rev.join("\n"));
    }

    let joined = parts.join("\n").trim().to_owned();
    if joined.chars().count() > max_chars {
        safe_trim_tail(&joined, max_chars)
    } else {
        joined
    }
}

fn detect_framework(tool_hint: Option<&str>, combined: &str) -> &'static str {
    let hint = tool_hint.unwrap_or("").trim().to_ascii_lowercase();

    static PYTEST_RE: OnceLock<Regex> = OnceLock::new();
    let pytest_re = PYTEST_RE.get_or_init(|| {
        Regex::new(
            r"(?m)(^=== test session starts ===$|^=+ .*passed.* in [0-9.]+s =+$|^\d+\s+(?:passed|failed|error|errors|skipped)\b.*\bin\s+[0-9.]+s\b)",
        )
        .expect("valid pytest regex")
    });

    static GO_TEST_RE: OnceLock<Regex> = OnceLock::new();
    let go_test_re = GO_TEST_RE.get_or_init(|| {
        Regex::new(r"(?m)(^(?:ok|\?|FAIL)\s+\S+\s+(?:[0-9.]+s|\(cached\))|--- FAIL:)")
            .expect("valid go test regex")
    });

    static CARGO_RE: OnceLock<Regex> = OnceLock::new();
    let cargo_re = CARGO_RE.get_or_init(|| {
        Regex::new(
            r"(?m)(^\s*(?:Compiling|Checking|Finished|Running|Doc-tests)\s+|^\s*test result:\s+(?:ok|FAILED)\.|^error(?:\[E\d+\])?:)",
        )
        .expect("valid cargo regex")
    });

    static TSC_RE: OnceLock<Regex> = OnceLock::new();
    let tsc_re = TSC_RE.get_or_init(|| Regex::new(r"(?m)error TS\d+:").expect("valid tsc regex"));

    static NPM_RE: OnceLock<Regex> = OnceLock::new();
    let npm_re = NPM_RE.get_or_init(|| {
        Regex::new(r"(?m)(^\s*(?:FAIL|PASS)\s+\S+|^\s*Test Files\s+\d+)").expect("valid npm regex")
    });

    if hint == "pytest" || pytest_re.is_match(combined) {
        return "pytest";
    }
    if hint == "go_test" || go_test_re.is_match(combined) {
        return "go_test";
    }
    if hint == "cargo_check" || hint == "cargo_test" || cargo_re.is_match(combined) {
        return "cargo";
    }
    if tsc_re.is_match(combined) {
        return "tsc";
    }
    if hint == "npm_test" || hint == "bun_test" || npm_re.is_match(combined) {
        return "npm";
    }
    "generic"
}

fn compact_cargo(lines: &[&str], passed: bool, max_chars: usize) -> String {
    let non_empty: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|ln| !ln.trim().is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    if passed {
        let kept: Vec<&str> = non_empty
            .iter()
            .copied()
            .filter(|ln| {
                let s = ln.trim_start();
                s.starts_with("Finished")
                    || s.starts_with("test result:")
                    || s.starts_with("warning:")
            })
            .collect();
        let slice = if kept.is_empty() {
            &non_empty[non_empty.len().saturating_sub(5)..]
        } else {
            &kept[kept.len().saturating_sub(8)..]
        };
        return join_head_tail_bounded(slice, max_chars, 0.35, None, None, "");
    }

    static LINE_NUM_PIPE_RE: OnceLock<Regex> = OnceLock::new();
    let line_num_pipe_re =
        LINE_NUM_PIPE_RE.get_or_init(|| Regex::new(r"^\d+\s*\|").expect("valid line pipe regex"));

    let mut kept: Vec<&str> = Vec::new();
    for &ln in &non_empty {
        let s = ln.trim_start();
        if s.starts_with("Compiling ")
            || s.starts_with("Checking ")
            || s.starts_with("Downloading ")
            || s.starts_with("Downloaded ")
            || s.starts_with("Updating ")
            || s.starts_with("Fresh ")
        {
            continue;
        }
        if s.starts_with("error")
            || s.starts_with("-->")
            || s.starts_with('|')
            || s.starts_with('=')
            || s.starts_with("test ")
            || s.starts_with("failures:")
            || s.starts_with("thread ")
            || line_num_pipe_re.is_match(s)
        {
            kept.push(ln);
        }
    }
    let slice = if kept.is_empty() {
        &non_empty[non_empty.len().saturating_sub(35)..]
    } else {
        &kept[..]
    };
    join_head_tail_bounded(slice, max_chars, 0.55, None, None, "")
}

fn compact_pytest(lines: &[&str], passed: bool, max_chars: usize) -> String {
    let non_empty: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|ln| !ln.trim().is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    if passed {
        static PASS_SUMMARY_RE: OnceLock<Regex> = OnceLock::new();
        let pass_re = PASS_SUMMARY_RE.get_or_init(|| {
            Regex::new(r"(?i)\b(passed|skipped|xfailed|xpassed|warnings? summary|no tests ran)\b")
                .expect("valid pytest pass regex")
        });
        let kept: Vec<&str> = non_empty
            .iter()
            .copied()
            .filter(|ln| pass_re.is_match(ln) && !ln.starts_with("collecting "))
            .collect();
        let slice = if kept.is_empty() {
            &non_empty[non_empty.len().saturating_sub(4)..]
        } else {
            &kept[kept.len().saturating_sub(6)..]
        };
        return join_head_tail_bounded(slice, max_chars, 0.35, None, None, "");
    }

    static PY_LOC_RE: OnceLock<Regex> = OnceLock::new();
    let py_loc_re = PY_LOC_RE.get_or_init(|| Regex::new(r"\.py:\d+:").expect("valid py loc regex"));
    static SUMMARY_BANNER_RE: OnceLock<Regex> = OnceLock::new();
    let summary_banner_re = SUMMARY_BANNER_RE
        .get_or_init(|| Regex::new(r"(?i)^=+ .*(failed|error|passed).* =+$").expect("banner"));

    let mut body_kept: Vec<&str> = Vec::new();
    let mut summary_kept: Vec<&str> = Vec::new();
    let mut in_short_summary = false;

    for &ln in &non_empty {
        let s = ln.trim();
        if s.to_ascii_lowercase().contains("short test summary info") {
            in_short_summary = true;
            summary_kept.push(ln);
            continue;
        }
        if in_short_summary {
            summary_kept.push(ln);
            continue;
        }
        if summary_banner_re.is_match(s) {
            summary_kept.push(ln);
            continue;
        }
        if s.starts_with("FAILED ")
            || s.starts_with("ERROR ")
            || s.starts_with("E   ")
            || s.starts_with("AssertionError")
            || s.starts_with("Traceback (most recent call last):")
            || s.starts_with("File \"")
            || s.starts_with("> ")
            || (s.starts_with("___") && s.ends_with("___"))
            || (py_loc_re.is_match(s) && !s.contains("site-packages") && !s.contains("_pytest"))
        {
            body_kept.push(ln);
        }
    }

    if body_kept.is_empty() && summary_kept.is_empty() {
        let tail = &non_empty[non_empty.len().saturating_sub(30)..];
        return join_head_tail_bounded(tail, max_chars, 0.45, None, None, "");
    }
    if !summary_kept.is_empty() {
        let summary_reserve = max_chars.min(1_500.min(120.max(max_chars / 2)));
        let summary_text =
            join_head_tail_bounded(&summary_kept, summary_reserve, 0.35, None, None, "");
        if body_kept.is_empty() {
            return join_head_tail_bounded(&summary_kept, max_chars, 0.35, None, None, "");
        }
        let body_budget = max_chars.saturating_sub(summary_text.chars().count() + 1);
        if body_budget > 40 {
            let body_text = join_head_tail_bounded(&body_kept, body_budget, 0.55, None, None, "");
            if !body_text.is_empty() {
                return format!("{body_text}\n{summary_text}").trim().to_owned();
            }
        }
        return summary_text;
    }
    join_head_tail_bounded(&body_kept, max_chars, 0.55, None, None, "")
}

fn compact_go_test(lines: &[&str], passed: bool, max_chars: usize) -> String {
    let non_empty: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|ln| !ln.trim().is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    if passed {
        let kept: Vec<&str> = non_empty
            .iter()
            .copied()
            .filter(|ln| ln.starts_with("ok") || ln.starts_with("PASS") || ln.starts_with('?'))
            .collect();
        let slice = if kept.is_empty() {
            &non_empty[non_empty.len().saturating_sub(6)..]
        } else {
            &kept[..]
        };
        return join_head_tail_bounded(slice, max_chars, 0.35, None, None, "");
    }

    static GO_LOC_RE: OnceLock<Regex> = OnceLock::new();
    let go_loc_re = GO_LOC_RE.get_or_init(|| Regex::new(r"\.go:\d+:").expect("valid go loc regex"));
    let kept: Vec<&str> = non_empty
        .iter()
        .copied()
        .filter(|ln| {
            let s = ln.trim_start();
            s.starts_with("--- FAIL:")
                || s.starts_with("FAIL")
                || s.starts_with("panic:")
                || s.starts_with("Error:")
                || go_loc_re.is_match(ln)
        })
        .collect();
    let slice = if kept.is_empty() {
        &non_empty[non_empty.len().saturating_sub(30)..]
    } else {
        &kept[..]
    };
    join_head_tail_bounded(slice, max_chars, 0.55, None, None, "")
}

fn compact_tsc_or_npm(lines: &[&str], passed: bool, max_chars: usize) -> String {
    let non_empty: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|ln| !ln.trim().is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    if passed {
        let kept: Vec<&str> = non_empty
            .iter()
            .copied()
            .filter(|ln| {
                let s = ln.trim_start();
                !s.starts_with("> ") && !s.starts_with("npm warn") && !s.starts_with("npm notice")
            })
            .collect();
        let slice = if kept.is_empty() {
            &non_empty[non_empty.len().saturating_sub(4)..]
        } else {
            &kept[kept.len().saturating_sub(8)..]
        };
        return join_head_tail_bounded(slice, max_chars, 0.35, None, None, "");
    }

    static JS_LOC_RE: OnceLock<Regex> = OnceLock::new();
    let js_loc_re = JS_LOC_RE
        .get_or_init(|| Regex::new(r"\.(ts|tsx|js|jsx|mjs|cjs)[:(]\d+").expect("valid js loc"));
    let kept: Vec<&str> = non_empty
        .iter()
        .copied()
        .filter(|ln| {
            let s = ln.trim();
            if s.starts_with("> ") || s.starts_with("npm warn") || s.starts_with("npm notice") {
                return false;
            }
            s.contains("error TS")
                || s.starts_with("FAIL ")
                || s.starts_with('✕')
                || s.starts_with('×')
                || s.starts_with("AssertionError")
                || s.starts_with("Expected")
                || s.starts_with("Received")
                || s.starts_with("Error:")
                || s.starts_with("TypeError:")
                || s.starts_with("ReferenceError:")
                || s.starts_with("Test Files")
                || s.starts_with("Tests ")
                || js_loc_re.is_match(s)
        })
        .collect();
    let slice = if kept.is_empty() {
        &non_empty[non_empty.len().saturating_sub(35)..]
    } else {
        &kept[..]
    };
    join_head_tail_bounded(slice, max_chars, 0.55, None, None, "")
}

fn compact_generic(lines: &[&str], passed: bool, max_chars: usize, raw_combined: &str) -> String {
    let stripped = raw_combined.trim();
    if (stripped.starts_with('{') || stripped.starts_with('['))
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(stripped)
        && let Ok(minified) = serde_json::to_string(&parsed)
    {
        let min_len = minified.chars().count();
        if min_len <= max_chars {
            return minified;
        }
        let notice = format!(
            "\n... [json truncated: {min_len} chars > max_chars={max_chars}; rerun with compact=false]"
        );
        let notice_chars = notice.chars().count();
        if notice_chars + 20 <= max_chars {
            let head_budget = max_chars - notice_chars;
            return format!("{}{}", safe_trim_head(&minified, head_budget), notice);
        }
        return safe_trim_head(&minified, max_chars);
    }

    let non_empty: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|ln| !ln.trim().is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    if passed {
        if stripped.chars().count() <= max_chars.min(2_400) {
            return stripped.to_owned();
        }
        return join_head_tail_bounded(
            &non_empty,
            max_chars,
            0.35,
            Some(15),
            Some(25),
            "; rerun with compact=false for full output",
        );
    }

    static SIGNAL_RE: OnceLock<Regex> = OnceLock::new();
    let signal_re = SIGNAL_RE.get_or_init(|| {
        Regex::new(
            r"(?i)(error|exception|failed|traceback|assertion|fatal|denied|refused|cannot|invalid)",
        )
        .expect("valid signal regex")
    });

    let mut selected = BTreeSet::new();
    for (idx, &ln) in non_empty.iter().enumerate() {
        if signal_re.is_match(ln) {
            let start = idx.saturating_sub(1);
            let end = (idx + 2).min(non_empty.len());
            for k in start..end {
                selected.insert(k);
            }
        }
    }
    let tail_start = non_empty.len().saturating_sub(10);
    for idx in tail_start..non_empty.len() {
        selected.insert(idx);
    }
    let kept: Vec<&str> = selected.into_iter().map(|i| non_empty[i]).collect();
    join_head_tail_bounded(
        &kept,
        max_chars,
        0.55,
        None,
        None,
        "; rerun with compact=false for full output",
    )
}

/// Compact post-redaction command output into a high-signal summary.
pub fn compact_command_output(
    combined: &str,
    tool_hint: Option<&str>,
    passed: bool,
    max_chars: usize,
) -> CompactResult {
    let trimmed = combined.trim();
    let orig_len = trimmed.chars().count();
    let cap = max_chars.clamp(MIN_COMPACT_CHARS, MAX_COMPACT_CHARS);
    let fw = detect_framework(tool_hint, trimmed);

    if orig_len == 0 {
        return CompactResult {
            compacted: false,
            summary: String::new(),
            original_chars: 0,
            compacted_chars: 0,
            saved_pct: 0.0,
            framework: fw,
        };
    }

    let normalized = trimmed.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().map(str::trim_end).collect();
    let mut summary = match fw {
        "pytest" => compact_pytest(&lines, passed, cap),
        "go_test" => compact_go_test(&lines, passed, cap),
        "cargo" => compact_cargo(&lines, passed, cap),
        "tsc" | "npm" => compact_tsc_or_npm(&lines, passed, cap),
        _ => compact_generic(&lines, passed, cap, trimmed),
    };

    if summary.is_empty() && !trimmed.is_empty() {
        summary = safe_trim_tail(trimmed, cap);
    } else if summary.chars().count() > cap {
        summary = safe_trim_tail(&summary, cap);
    }

    let comp_len = summary.chars().count();
    let saved_pct = if orig_len > 0 {
        ((1.0 - (comp_len as f64 / orig_len as f64)) * 100.0).max(0.0)
    } else {
        0.0
    };
    let saved_pct = (saved_pct * 10.0).round() / 10.0;

    CompactResult {
        compacted: comp_len < orig_len,
        summary,
        original_chars: orig_len,
        compacted_chars: comp_len,
        saved_pct,
        framework: fw,
    }
}

/// Infer a concise, actionable diagnostic hint when a command exits non-zero.
pub fn infer_exec_failure_hint(
    exit_code: Option<i32>,
    combined_output: &str,
    tool_hint: Option<&str>,
) -> Option<&'static str> {
    if exit_code == Some(0) {
        return None;
    }
    let lower = combined_output.to_ascii_lowercase();
    if exit_code == Some(127)
        || lower.contains("command not found")
        || lower.contains("not recognized as an internal or external command")
        || lower.contains("is not recognized as the name of a cmdlet")
    {
        return Some(
            "Binary/command not found on PATH; verify installation or use an explicit path.",
        );
    }
    if exit_code == Some(126)
        || lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("eacces")
    {
        return Some("Permission denied; check file execute bits, ownership, or locked files.");
    }
    if lower.contains("modulenotfounderror") || lower.contains("no module named ") {
        return Some(
            "Missing Python module; verify the active virtualenv or install dependencies.",
        );
    }
    if lower.contains("could not find `cargo.toml`") || lower.contains("could not find cargo.toml")
    {
        return Some(
            "Cargo.toml not found in working directory; pass the crate subpath or switch workspace.",
        );
    }
    if lower.contains("cannot find module") || lower.contains("err_module_not_found") {
        return Some(
            "Missing Node/JS module; check node_modules or run the package manager install.",
        );
    }
    if lower.contains("address already in use") || lower.contains("eaddrinuse") {
        return Some(
            "Network port is already in use; stop the conflicting process or choose another port.",
        );
    }
    if lower.contains("index.lock") || lower.contains(".git/") && lower.contains(".lock") {
        return Some(
            "Git lock file detected; another git process may be running or a stale .lock file remains.",
        );
    }
    if exit_code == Some(137) || lower.contains("out of memory") {
        return Some(
            "Process was killed (exit 137 / OOM); reduce parallelism or memory footprint.",
        );
    }
    if tool_hint.is_some_and(|t| t.contains("cargo"))
        && lower.contains("blocking waiting for file lock")
    {
        return Some(
            "Cargo is waiting on a target directory lock; wait for the other build to finish.",
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_pass_compacts_compiling_noise() {
        let mut raw = String::new();
        for i in 0..80 {
            raw.push_str(&format!("   Compiling crate_{i} v0.1.0\n"));
        }
        raw.push_str("    Finished `dev` profile [unoptimized + debuginfo] target(s) in 12.34s\n");
        let res = compact_command_output(&raw, Some("cargo_check"), true, 4000);
        assert_eq!(res.framework, "cargo");
        assert!(res.compacted);
        assert!(res.summary.contains("Finished"));
        assert!(!res.summary.contains("Compiling crate_0"));
        assert!(res.saved_pct > 80.0);
    }

    #[test]
    fn cargo_fail_keeps_errors_and_drops_compiling() {
        let mut raw = String::new();
        for i in 0..40 {
            raw.push_str(&format!("   Compiling dep_{i} v0.1.0\n"));
        }
        raw.push_str("error[E0308]: mismatched types\n");
        raw.push_str(" --> src/main.rs:12:5\n");
        raw.push_str("  |\n");
        raw.push_str("12 |     let x: u32 = \"hi\";\n");
        raw.push_str("error: could not compile `app`\n");
        let res = compact_command_output(&raw, Some("cargo_check"), false, 4000);
        assert_eq!(res.framework, "cargo");
        assert!(res.compacted);
        assert!(res.summary.contains("error[E0308]"));
        assert!(res.summary.contains("src/main.rs:12:5"));
        assert!(!res.summary.contains("Compiling dep_0"));
    }

    #[test]
    fn pytest_fail_preserves_short_summary_and_errors() {
        let mut raw = String::from("=== test session starts ===\n");
        for i in 0..60 {
            raw.push_str(&format!("tests/test_ok.py::test_{i} PASSED\n"));
        }
        raw.push_str("FAILED tests/test_auth.py::test_login - AssertionError: 401 != 200\n");
        raw.push_str(
            "=========================== short test summary info ============================\n",
        );
        raw.push_str("FAILED tests/test_auth.py::test_login - AssertionError: 401 != 200\n");
        raw.push_str(
            "========================= 1 failed, 60 passed in 2.11s =========================\n",
        );
        let res = compact_command_output(&raw, None, false, 4000);
        assert_eq!(res.framework, "pytest");
        assert!(res.compacted);
        assert!(res.summary.contains("short test summary info"));
        assert!(res.summary.contains("1 failed, 60 passed"));
        assert!(!res.summary.contains("test_0 PASSED"));
    }

    #[test]
    fn redaction_markers_are_never_sliced_in_half() {
        let prefix = "A".repeat(295);
        let raw = format!("{prefix}[REDACTED:GITHUB_TOKEN] trailing_text");
        let trimmed = safe_trim_head(&raw, 305);
        assert!(!trimmed.contains("[REDACT") || trimmed.contains("[REDACTED:GITHUB_TOKEN]"));
        assert_eq!(trimmed, prefix);
    }

    #[test]
    fn generic_json_is_minified_without_head_chopping() {
        let raw = "{\n  \"status\": \"ok\",\n  \"items\": [\n    1,\n    2,\n    3\n  ]\n}";
        let res = compact_command_output(raw, None, true, 300);
        assert_eq!(res.framework, "generic");
        assert_eq!(res.summary, r#"{"items":[1,2,3],"status":"ok"}"#);
    }

    #[test]
    fn infer_exec_failure_hint_detects_common_failure_modes() {
        assert!(infer_exec_failure_hint(Some(0), "command not found", None).is_none());
        assert!(
            infer_exec_failure_hint(Some(127), "sh: foo: command not found", None)
                .unwrap()
                .contains("PATH")
        );
        assert!(
            infer_exec_failure_hint(
                Some(1),
                "ModuleNotFoundError: No module named 'httpx'",
                None
            )
            .unwrap()
            .contains("Python")
        );
        assert!(
            infer_exec_failure_hint(
                Some(1),
                "error: could not find `Cargo.toml`",
                Some("cargo_check"),
            )
            .unwrap()
            .contains("Cargo.toml")
        );
    }
}
