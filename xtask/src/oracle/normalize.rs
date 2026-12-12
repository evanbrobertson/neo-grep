//! The only differences the oracle forgives: wall-clock time and the binary name.

/// Replaces the object after every `"elapsed":` or `"elapsed_total":` key with `{}`.
///
/// The objects hold `secs`, `nanos`, and `human` and never nest.
pub fn json_elapsed(bytes: &[u8]) -> Vec<u8> {
    const KEYS: [&[u8]; 2] = [b"\"elapsed\":{", b"\"elapsed_total\":{"];
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let rest = &bytes[index..];
        let key = KEYS.iter().find(|key| rest.starts_with(key));
        let Some(key) = key else {
            out.push(bytes[index]);
            index += 1;
            continue;
        };
        out.extend_from_slice(&key[..key.len() - 1]);
        out.extend_from_slice(b"{}");
        let close = rest.iter().position(|&byte| byte == b'}');
        index += close.map_or(rest.len(), |offset| offset + 1);
    }
    assert!(out.len() <= bytes.len());
    out
}

fn is_seconds_line(line: &[u8]) -> Option<usize> {
    let digits = line.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let tail = &line[digits..];
    let fraction = tail.strip_prefix(b".")?;
    let fraction_digits = fraction
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let after = &fraction[fraction_digits..];
    let ends_well =
        after == b" seconds" || after == b" seconds total" || after == b" seconds spent searching";
    (digits > 0 && fraction_digits > 0 && ends_well).then_some(digits + 1 + fraction_digits)
}

/// Replaces the number on the `N seconds ...` lines of `--stats` with `0`.
pub fn stats_seconds(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for piece in bytes.split_inclusive(|&byte| byte == b'\n') {
        let unterminated = piece.strip_suffix(b"\n").unwrap_or(piece);
        let line = unterminated.strip_suffix(b"\r").unwrap_or(unterminated);
        match is_seconds_line(line) {
            Some(number_len) => {
                out.push(b'0');
                out.extend_from_slice(&piece[number_len..]);
            }
            None => out.extend_from_slice(piece),
        }
    }
    out
}

/// Rewrites a leading `neog:` to `rg:` on every line, so the two binaries' messages compare.
pub fn binary_name(bytes: &[u8]) -> Vec<u8> {
    const OURS: &[u8] = b"neog:";
    let mut out = Vec::with_capacity(bytes.len());
    for piece in bytes.split_inclusive(|&byte| byte == b'\n') {
        match piece.strip_prefix(OURS) {
            Some(rest) => {
                out.extend_from_slice(b"rg:");
                out.extend_from_slice(rest);
            }
            None => out.extend_from_slice(piece),
        }
    }
    out
}

/// The stdout normalization a case needs, decided from its arguments.
pub fn stdout_for(args: &[String], bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    if args.iter().any(|argument| argument == "--json") {
        out = json_elapsed(&out);
    }
    if args.iter().any(|argument| argument == "--stats") {
        out = stats_seconds(&out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_objects_are_blanked_wherever_they_appear() {
        let json = br#"{"stats":{"elapsed":{"secs":0,"nanos":7,"human":"0.1s"},"x":1}}"#;
        assert_eq!(json_elapsed(json), br#"{"stats":{"elapsed":{},"x":1}}"#);
        let total = br#"{"elapsed_total":{"human":"1s","nanos":2,"secs":0},"y":2}"#;
        assert_eq!(json_elapsed(total), br#"{"elapsed_total":{},"y":2}"#);
        assert_eq!(json_elapsed(b"no timing here"), b"no timing here");
    }

    #[test]
    fn stats_seconds_lines_lose_their_number_only() {
        let text = b"1 files searched\n0.000004 seconds spent searching\n12.5 seconds total\n";
        let want = b"1 files searched\n0 seconds spent searching\n0 seconds total\n";
        assert_eq!(stats_seconds(text), want);
        let terminal = b"0.5 seconds total\r\n";
        assert_eq!(stats_seconds(terminal), b"0 seconds total\r\n");
        let other = b"3.2 seconds of music\nversion 1.0 seconds\n";
        assert_eq!(stats_seconds(other), other);
    }

    #[test]
    fn only_a_leading_binary_name_is_rewritten() {
        let text = b"neog: a: No such file\nnot neog: here\nneog:x\n";
        assert_eq!(
            binary_name(text),
            b"rg: a: No such file\nnot neog: here\nrg:x\n"
        );
    }

    #[test]
    fn stdout_normalization_follows_the_flags() {
        let json_args = vec![String::from("--json")];
        let text = br#"{"elapsed":{"secs":1}}"#;
        assert_eq!(stdout_for(&json_args, text), br#"{"elapsed":{}}"#);
        assert_eq!(stdout_for(&[], text), text);
    }
}
