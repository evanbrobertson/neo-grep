//! Unsorted parallel output: per-file blocks must match a serial run, and never interleave.

use crate::oracle::diff::explain_stream;

/// How a case's output divides into per-file blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Every line starts with `path:`; a block is the run of lines of one path.
    PathPrefix,
    /// `--heading -n`: a path line followed by `N:` or `N-` content lines.
    Heading,
    /// `--json`: `begin` through `end` for one path, plus the closing `summary`.
    Json,
    /// Each line stands alone (`-c`, `-l`, `--files`).
    Lines,
}

fn lines_of(output: &[u8]) -> Vec<&[u8]> {
    output.split_inclusive(|&byte| byte == b'\n').collect()
}

fn printable(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_owned()
}

fn path_prefix_blocks(output: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut seen: Vec<&[u8]> = Vec::new();
    let mut current: Option<&[u8]> = None;
    for line in lines_of(output) {
        let colon = line.iter().position(|&byte| byte == b':');
        let path = colon.map_or(&line[..0], |index| &line[..index]);
        if path.is_empty() {
            return Err(format!("line without a path prefix: {:?}", printable(line)));
        }
        if current != Some(path) {
            if seen.contains(&path) {
                let name = printable(path);
                return Err(format!("lines of `{name}` are split by another file"));
            }
            seen.push(path);
            current = Some(path);
            blocks.push(Vec::new());
        }
        if let Some(block) = blocks.last_mut() {
            block.extend_from_slice(line);
        }
    }
    Ok(blocks)
}

fn is_content_line(line: &[u8]) -> bool {
    let digits = line.iter().take_while(|byte| byte.is_ascii_digit()).count();
    digits > 0 && matches!(line.get(digits), Some(b':' | b'-'))
}

fn heading_blocks(output: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut headings: Vec<&[u8]> = Vec::new();
    for line in lines_of(output) {
        if line == b"\n" {
            continue;
        }
        if is_content_line(line) {
            let Some(block) = blocks.last_mut() else {
                return Err(format!("content before any heading: {:?}", printable(line)));
            };
            block.extend_from_slice(line);
        } else if headings.contains(&line) {
            let name = printable(line);
            return Err(format!(
                "heading `{name}` appears twice: its block is split"
            ));
        } else {
            headings.push(line);
            blocks.push(line.to_vec());
        }
    }
    Ok(blocks)
}

fn json_path(line: &[u8]) -> Option<&[u8]> {
    const KEYS: [&[u8]; 2] = [b"\"path\":{\"text\":\"", b"\"path\":{\"bytes\":\""];
    KEYS.iter().find_map(|key| {
        let start = line.windows(key.len()).position(|window| window == *key)?;
        let rest = &line[start + key.len()..];
        let end = rest.iter().position(|&byte| byte == b'"')?;
        Some(&rest[..end])
    })
}

fn json_kind(line: &[u8]) -> Option<&'static str> {
    const KINDS: [&str; 5] = ["begin", "match", "context", "end", "summary"];
    KINDS.into_iter().find(|kind| {
        let needle = format!("\"type\":\"{kind}\"");
        let bytes = needle.as_bytes();
        line.windows(bytes.len()).any(|window| window == bytes)
    })
}

fn json_blocks(output: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut open: Option<(&[u8], Vec<u8>)> = None;
    for line in lines_of(output) {
        let kind =
            json_kind(line).ok_or_else(|| format!("not a message: {:?}", printable(line)))?;
        match (kind, open.as_mut()) {
            ("begin", None) => open = Some((json_path(line).unwrap_or(b""), line.to_vec())),
            ("summary", None) => blocks.push(line.to_vec()),
            ("match" | "context" | "end", Some((path, block))) => {
                if json_path(line).unwrap_or(b"") != *path {
                    return Err(format!(
                        "{kind} of another file inside `{}`",
                        printable(path)
                    ));
                }
                block.extend_from_slice(line);
            }
            _ => return Err(format!("unexpected {kind} message: {:?}", printable(line))),
        }
        if kind == "end" {
            blocks.extend(open.take().map(|(_, block)| block));
        }
    }
    match open {
        Some((path, _)) => Err(format!("block of `{}` never ends", printable(path))),
        None => Ok(blocks),
    }
}

/// Splits `output` into per-file blocks, failing when files interleave.
pub fn split_blocks(shape: Shape, output: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    match shape {
        Shape::PathPrefix => path_prefix_blocks(output),
        Shape::Heading => heading_blocks(output),
        Shape::Json => json_blocks(output),
        Shape::Lines => Ok(lines_of(output).into_iter().map(<[u8]>::to_vec).collect()),
    }
}

/// Checks that `actual` forms the same multiset of blocks as `expected` and does not
/// interleave files. Both are already normalized.
pub fn compare_block_sets(shape: Shape, expected: &[u8], actual: &[u8]) -> Result<(), String> {
    let mut want = split_blocks(shape, expected)
        .map_err(|error| format!("reference output is unusable ({error})"))?;
    let mut got = split_blocks(shape, actual).map_err(|error| format!("interleaved: {error}"))?;
    want.sort();
    got.sort();
    if want.len() != got.len() {
        return Err(format!("expected {} blocks, got {}", want.len(), got.len()));
    }
    for (index, (left, right)) in want.iter().zip(&got).enumerate() {
        if let Some(why) = explain_stream(&format!("sorted block {index}"), left, right) {
            return Err(why);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_and_reordered_blocks_are_equal() {
        let serial = b"a.txt:1:x\na.txt:2:x\nb.txt:7:x\n";
        let parallel = b"b.txt:7:x\na.txt:1:x\na.txt:2:x\n";
        assert_eq!(
            compare_block_sets(Shape::PathPrefix, serial, parallel),
            Ok(())
        );
    }

    #[test]
    fn lines_of_two_files_interleaving_are_detected() {
        let serial = b"a.txt:1:x\na.txt:2:x\nb.txt:7:x\n";
        let mixed = b"a.txt:1:x\nb.txt:7:x\na.txt:2:x\n";
        let error = compare_block_sets(Shape::PathPrefix, serial, mixed).unwrap_err();
        assert!(error.starts_with("interleaved:"), "{error}");
        assert!(error.contains("a.txt"), "{error}");
    }

    #[test]
    fn a_missing_or_changed_block_is_detected() {
        let serial = b"a.txt:1:x\nb.txt:7:x\n";
        let missing = compare_block_sets(Shape::PathPrefix, serial, b"a.txt:1:x\n");
        assert!(missing.unwrap_err().contains("expected 2 blocks"));
        let changed = compare_block_sets(Shape::PathPrefix, serial, b"a.txt:1:x\nb.txt:7:y\n");
        assert!(changed.unwrap_err().contains("differs at byte offset"));
    }

    #[test]
    fn heading_blocks_ignore_separator_lines_and_order() {
        let serial = b"a.txt\n1:x\n2:y\n\nb.txt\n3:z\n";
        let parallel = b"b.txt\n3:z\na.txt\n1:x\n2:y\n";
        assert_eq!(compare_block_sets(Shape::Heading, serial, parallel), Ok(()));
        let split = b"a.txt\n1:x\nb.txt\n3:z\na.txt\n2:y\n";
        assert!(compare_block_sets(Shape::Heading, serial, split).is_err());
    }

    #[test]
    fn json_blocks_run_from_begin_to_end() {
        let a = "{\"type\":\"begin\",\"data\":{\"path\":{\"text\":\"a\"}}}\n";
        let m = "{\"type\":\"match\",\"data\":{\"path\":{\"text\":\"a\"}}}\n";
        let e = "{\"type\":\"end\",\"data\":{\"path\":{\"text\":\"a\"}}}\n";
        let b = a.replace("\"a\"", "\"b\"");
        let serial = format!("{a}{m}{e}{b}{}", b.replace("begin", "end"));
        let swapped = format!("{b}{}{a}{m}{e}", b.replace("begin", "end"));
        assert_eq!(
            compare_block_sets(Shape::Json, serial.as_bytes(), swapped.as_bytes()),
            Ok(())
        );
        let torn = format!("{a}{b}{m}{e}");
        let error = split_blocks(Shape::Json, torn.as_bytes()).unwrap_err();
        assert!(error.contains("unexpected begin"), "{error}");
        let foreign = format!("{a}{}{e}", m.replace("\"a\"", "\"b\""));
        let error = split_blocks(Shape::Json, foreign.as_bytes()).unwrap_err();
        assert!(error.contains("another file"), "{error}");
    }

    #[test]
    fn single_lines_compare_as_a_multiset() {
        let serial = b"a.txt:1\nb.txt:2\n";
        assert_eq!(
            compare_block_sets(Shape::Lines, serial, b"b.txt:2\na.txt:1\n"),
            Ok(())
        );
        assert!(compare_block_sets(Shape::Lines, serial, b"b.txt:2\na.txt:2\n").is_err());
    }
}
