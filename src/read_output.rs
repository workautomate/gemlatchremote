//! Complete-line batch output with Max-Min Fair water-filling and a machine-readable
//! continuation footer.
use std::fmt::Write;
use std::io;

use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("writing to String");
    }
    hex
}

pub(crate) struct Fragment {
    pub path: String,
    pub text: String,
    pub sha256: String,
    pub total: usize,
    pub start: usize,
    pub end: usize,
}

fn render_fragment_rows(
    fragment: &Fragment,
    cancel: &CancellationToken,
) -> io::Result<(String, Vec<(usize, String)>)> {
    let header = format!(
        "=== {} [Lines {}-{} / {}, sha256:{}] ===\n",
        fragment.path, fragment.start, fragment.end, fragment.total, fragment.sha256,
    );
    let mut rows = Vec::new();
    if fragment.start <= fragment.end {
        for (line, text) in fragment
            .text
            .lines()
            .chain(std::iter::repeat(""))
            .enumerate()
            .take(fragment.end)
            .skip(fragment.start - 1)
        {
            if cancel.is_cancelled() {
                return Err(io::Error::other("execution was cancelled"));
            }
            rows.push((line + 1, format!("L{}: {text}\n", line + 1)));
        }
    }
    Ok((header, rows))
}

fn build_footer(fragments: &[Fragment], last: &[Option<usize>], max_bytes: usize) -> String {
    let resume = fragments
        .iter()
        .zip(last.iter().copied())
        .filter_map(|(fragment, last_line)| {
            let next = last_line.map_or(fragment.start, |line| line + 1);
            (next <= fragment.end).then(|| {
                json!({
                    "path": fragment.path,
                    "last_output_line": last_line,
                    "remaining_start_line": next,
                    "remaining_end_line": fragment.end,
                    "total_lines": fragment.total,
                })
            })
        })
        .collect::<Vec<_>>();
    format!(
        "\n[BATCH_READ_TRUNCATION]\n{}\n",
        json!({
            "truncated": true,
            "max_bytes": max_bytes,
            "reason": "complete-line byte budget; resume using remaining line ranges",
            "resume": resume,
        })
    )
}

/// Compute Max-Min Fair water-filling per-fragment byte budgets so small files are never
/// starved by an oversized earlier file in the same batch.
fn water_fill_budgets(demands: &[usize], total_budget: usize) -> Vec<usize> {
    let n = demands.len();
    let mut alloc = vec![0usize; n];
    if n == 0 || total_budget == 0 {
        return alloc;
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| demands[i]);

    let mut remaining_budget = total_budget;
    let mut remaining_count = n;
    for idx in order {
        let fair = remaining_budget / remaining_count;
        let give = demands[idx].min(fair);
        alloc[idx] = give;
        remaining_budget = remaining_budget.saturating_sub(give);
        remaining_count -= 1;
    }
    alloc
}

pub(crate) fn render(
    fragments: &[Fragment],
    max_bytes: usize,
    cancel: &CancellationToken,
) -> io::Result<String> {
    let mut prepared = Vec::with_capacity(fragments.len());
    let mut full_sizes = Vec::with_capacity(fragments.len());
    let mut total_full_bytes = 0usize;

    for fragment in fragments {
        let (header, rows) = render_fragment_rows(fragment, cancel)?;
        let empty_note_len = if fragment.start > fragment.end {
            "(no lines in requested range)\n".len()
        } else {
            0
        };
        let rows_bytes: usize = rows.iter().map(|(_, r)| r.len()).sum();
        let size = header.len() + empty_note_len + rows_bytes;
        total_full_bytes = total_full_bytes.saturating_add(size);
        full_sizes.push(size);
        prepared.push((header, rows));
    }

    // Fast path: everything fits without truncation.
    if total_full_bytes <= max_bytes {
        let mut output = String::with_capacity(total_full_bytes);
        for (fragment, (header, rows)) in fragments.iter().zip(prepared.iter()) {
            output.push_str(header);
            if fragment.start > fragment.end {
                output.push_str("(no lines in requested range)\n");
            }
            for (_, row) in rows {
                output.push_str(row);
            }
        }
        return Ok(output);
    }

    // Worst-case footer reserve (all fragments unfinished).
    let worst_last = vec![None; fragments.len()];
    let worst_footer = build_footer(fragments, &worst_last, max_bytes);
    if worst_footer.len() > max_bytes {
        return Err(io::Error::other(
            "max_response_bytes is too small for batch_read continuation metadata; increase the limit or shorten the request",
        ));
    }
    // Leave small slack for multi-digit `last_output_line` vs `null` in JSON.
    let footer_reserve = worst_footer.len().saturating_add(fragments.len() * 8);
    let body_budget = max_bytes.saturating_sub(footer_reserve);

    let budgets = water_fill_budgets(&full_sizes, body_budget);
    let mut output = String::with_capacity(max_bytes);
    let mut last = vec![None; fragments.len()];
    let mut checkpoints = vec![(0usize, last.clone())];

    for (index, (fragment, (header, rows))) in fragments.iter().zip(prepared.iter()).enumerate() {
        let cap = budgets[index];
        if cap < header.len() || output.len().saturating_add(header.len()) > max_bytes {
            continue;
        }
        output.push_str(header);
        let mut used = header.len();
        checkpoints.push((output.len(), last.clone()));

        if fragment.start > fragment.end {
            let note = "(no lines in requested range)\n";
            if used.saturating_add(note.len()) <= cap
                && output.len().saturating_add(note.len()) <= max_bytes
            {
                output.push_str(note);
                checkpoints.push((output.len(), last.clone()));
            }
            continue;
        }

        for (line_num, row) in rows {
            if used.saturating_add(row.len()) > cap
                || output.len().saturating_add(row.len()) > max_bytes
            {
                break;
            }
            output.push_str(row);
            used += row.len();
            last[index] = Some(*line_num);
            checkpoints.push((output.len(), last.clone()));
        }
    }

    while let Some((length, snap_last)) = checkpoints.pop() {
        let footer = build_footer(fragments, &snap_last, max_bytes);
        if length.saturating_add(footer.len()) <= max_bytes {
            output.truncate(length);
            output.push_str(&footer);
            return Ok(output);
        }
    }

    Err(io::Error::other(
        "max_response_bytes is too small for batch_read continuation metadata; increase the limit or shorten the request",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_lines_and_all_pending_files_survive_truncation() {
        let fragments = vec![
            Fragment {
                path: "中文.txt".into(),
                text: "中文一行\n".repeat(100),
                total: 100,
                sha256: "0123456789abcdef".into(),
                start: 2,
                end: 99,
            },
            Fragment {
                path: "next.txt".into(),
                text: "next\nlast\n".into(),
                total: 2,
                sha256: "0123456789abcdef".into(),
                start: 1,
                end: 2,
            },
        ];
        let output = render(&fragments, 1024, &CancellationToken::new()).unwrap();
        assert!(output.len() <= 1024);
        let (body, footer) = output.split_once("\n[BATCH_READ_TRUNCATION]\n").unwrap();
        let metadata: serde_json::Value = serde_json::from_str(footer).unwrap();
        // Water-filling prevents the large first file from starving the small second file.
        assert!(body.contains("=== next.txt"), "{body}");
        assert!(body.contains("L2: last"), "{body}");
        assert_eq!(metadata["resume"].as_array().unwrap().len(), 1);
        assert_eq!(metadata["resume"][0]["path"], "中文.txt");
        let last = metadata["resume"][0]["last_output_line"].as_u64().unwrap();
        assert_eq!(metadata["resume"][0]["remaining_start_line"], last + 1);
        assert_eq!(metadata["resume"][0]["remaining_end_line"], 99);
    }

    #[test]
    fn water_filling_balances_multiple_large_files_fairly() {
        let fragments = vec![
            Fragment {
                path: "big_a.txt".into(),
                text: "aaaa line\n".repeat(200),
                total: 200,
                sha256: "0123456789abcdef".into(),
                start: 1,
                end: 200,
            },
            Fragment {
                path: "big_b.txt".into(),
                text: "bbbb line\n".repeat(200),
                total: 200,
                sha256: "0123456789abcdef".into(),
                start: 1,
                end: 200,
            },
        ];
        let output = render(&fragments, 1500, &CancellationToken::new()).unwrap();
        assert!(output.len() <= 1500);
        assert!(output.contains("=== big_a.txt"));
        assert!(output.contains("=== big_b.txt"));
        let (_, footer) = output.split_once("\n[BATCH_READ_TRUNCATION]\n").unwrap();
        let metadata: serde_json::Value = serde_json::from_str(footer).unwrap();
        assert_eq!(metadata["resume"].as_array().unwrap().len(), 2);
        assert!(metadata["resume"][0]["last_output_line"].as_u64().unwrap() > 1);
        assert!(metadata["resume"][1]["last_output_line"].as_u64().unwrap() > 1);
    }

    #[test]
    fn oversized_first_line_is_not_partially_reported_as_read() {
        let fragments = vec![Fragment {
            path: "long.txt".into(),
            text: "中".repeat(1000),
            total: 1,
            sha256: "0123456789abcdef".into(),
            start: 1,
            end: 1,
        }];
        let output = render(&fragments, 512, &CancellationToken::new()).unwrap();
        assert!(output.contains("\"last_output_line\":null"));
        assert!(output.contains("\"remaining_start_line\":1"));
        assert!(!output.contains("L1:"));
    }
}
