//! Lightweight, zero-dependency sensitive credential redaction.
//!
//! Replaces API keys, tokens, JWTs, database connection strings with credentials,
//! and verification/OTP codes with `[REDACTED_SECRET]`.

pub const REDACTED_SECRET: &str = "[REDACTED_SECRET]";

/// Redact sensitive credentials and verification codes from `input`.
/// Fast-paths plain text with minimal allocations when no trigger patterns appear.
pub fn redact_secrets(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // 1. Database / broker connection strings with embedded credentials (`scheme://user:pass@host`)
        if let Some(end) = match_db_conn_string(input, i) {
            out.push_str(REDACTED_SECRET);
            i = end;
            continue;
        }

        // 2. Bearer token (`Bearer <token>`)
        if let Some((prefix_end, token_end)) = match_bearer_token(input, i) {
            out.push_str(&input[i..prefix_end]);
            out.push_str(REDACTED_SECRET);
            i = token_end;
            continue;
        }

        // 3. JWT (`eyJ... . eyJ... . ...`)
        if let Some(end) = match_jwt(input, i) {
            out.push_str(REDACTED_SECRET);
            i = end;
            continue;
        }

        // 4. Prefixed API keys / tokens (`sk-`, `ghp_`, `xoxb-`, `AKIA`, `AIza`, etc.)
        if let Some(end) = match_prefixed_secret(input, i) {
            out.push_str(REDACTED_SECRET);
            i = end;
            continue;
        }

        // 5. Verification code / OTP digits following a keyword
        if let Some((code_start, code_end)) = match_otp_after_keyword(input, i) {
            out.push_str(&input[i..code_start]);
            out.push_str(REDACTED_SECRET);
            i = code_end;
            continue;
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Redact secrets inside an `Option<String>` (e.g. window title or URL).
pub fn redact_opt(value: Option<&str>) -> Option<String> {
    value.map(redact_secrets)
}

fn is_boundary_before(s: &str, pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = s.as_bytes()[pos - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
}

fn is_bearer_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
}

fn is_b64url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

fn match_db_conn_string(s: &str, pos: usize) -> Option<usize> {
    if !is_boundary_before(s, pos) {
        return None;
    }
    const SCHEMES: &[&str] = &[
        "postgresql://",
        "postgres://",
        "mongodb+srv://",
        "mongodb://",
        "mysql://",
        "rediss://",
        "redis://",
        "amqps://",
        "amqp://",
    ];
    let rest = &s[pos..];
    let scheme_len = SCHEMES
        .iter()
        .find(|sch| {
            rest.len() >= sch.len()
                && rest.is_char_boundary(sch.len())
                && rest[..sch.len()].eq_ignore_ascii_case(sch)
        })?
        .len();

    let after_scheme = pos + scheme_len;
    let bytes = s.as_bytes();
    let mut end = after_scheme;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_whitespace()
            || matches!(
                b,
                b'"' | b'\'' | b'`' | b'<' | b'>' | b')' | b']' | b'}' | b','
            )
        {
            break;
        }
        end += 1;
    }

    let authority_and_path = &s[after_scheme..end];
    // Require `@` (embedded credentials like user:pass@host or :pass@host)
    let at_idx = authority_and_path.find('@')?;
    let userinfo = &authority_and_path[..at_idx];
    let host_part = &authority_and_path[at_idx + 1..];
    if userinfo.is_empty() || host_part.is_empty() {
        return None;
    }
    // Either `user:pass@host` or `:pass@host`
    if !userinfo.contains(':') {
        return None;
    }
    Some(end)
}

fn match_bearer_token(s: &str, pos: usize) -> Option<(usize, usize)> {
    if !is_boundary_before(s, pos) {
        return None;
    }
    let rest = &s[pos..];
    if rest.len() < 7 || !rest.is_char_boundary(7) || !rest[..7].eq_ignore_ascii_case("bearer ") {
        return None;
    }
    let bytes = s.as_bytes();
    let mut tok_start = pos + 7;
    while tok_start < bytes.len() && bytes[tok_start] == b' ' {
        tok_start += 1;
    }
    let mut tok_end = tok_start;
    while tok_end < bytes.len() && is_bearer_char(bytes[tok_end]) {
        tok_end += 1;
    }
    let tok_len = tok_end - tok_start;
    if tok_len < 16 {
        return None;
    }
    // Avoid redacting already-redacted placeholder
    if s[tok_start..tok_end].starts_with("REDACTED") {
        return None;
    }
    Some((tok_start, tok_end))
}

fn match_jwt(s: &str, pos: usize) -> Option<usize> {
    if !is_boundary_before(s, pos) {
        return None;
    }
    let rest = &s[pos..];
    if !rest.starts_with("eyJ") {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = pos;
    let mut seg1_len = 0;
    while i < bytes.len() && is_b64url_char(bytes[i]) {
        i += 1;
        seg1_len += 1;
    }
    if seg1_len < 10 || i >= bytes.len() || bytes[i] != b'.' {
        return None;
    }
    i += 1; // skip '.'
    if !s[i..].starts_with("eyJ") {
        return None;
    }
    let mut seg2_len = 0;
    while i < bytes.len() && is_b64url_char(bytes[i]) {
        i += 1;
        seg2_len += 1;
    }
    if seg2_len < 10 || i >= bytes.len() || bytes[i] != b'.' {
        return None;
    }
    i += 1; // skip '.'
    let mut seg3_len = 0;
    while i < bytes.len() && is_b64url_char(bytes[i]) {
        i += 1;
        seg3_len += 1;
    }
    if seg3_len < 10 {
        return None;
    }
    Some(i)
}

fn match_prefixed_secret(s: &str, pos: usize) -> Option<usize> {
    if !is_boundary_before(s, pos) {
        return None;
    }
    let rest = &s[pos..];
    let bytes = s.as_bytes();

    // AWS Access Key ID: AKIA + 16 uppercase alphanumeric
    if rest.starts_with("AKIA") && bytes.len() >= pos + 20 {
        let tail = &bytes[pos + 4..pos + 20];
        if tail
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            let end = pos + 20;
            if end == bytes.len() || !bytes[end].is_ascii_alphanumeric() {
                return Some(end);
            }
        }
    }

    // Google API key: AIza + >= 30 base64url chars
    if rest.starts_with("AIza") {
        let mut end = pos + 4;
        while end < bytes.len() && is_b64url_char(bytes[end]) {
            end += 1;
        }
        if end - (pos + 4) >= 30 {
            return Some(end);
        }
    }

    const PREFIXES: &[(&str, usize)] = &[
        ("sk-ant-", 16),
        ("sk-proj-", 16),
        ("sk-svcacct-", 16),
        ("sk-", 16),
        ("sk_live_", 16),
        ("sk_test_", 16),
        ("rk_live_", 16),
        ("rk_test_", 16),
        ("github_pat_", 20),
        ("ghp_", 20),
        ("gho_", 20),
        ("ghu_", 20),
        ("ghs_", 20),
        ("ghr_", 20),
        ("xoxb-", 16),
        ("xoxp-", 16),
        ("xoxa-", 16),
        ("xoxr-", 16),
        ("xoxs-", 16),
        ("glpat-", 16),
        ("npm_", 20),
    ];

    for &(prefix, min_tail) in PREFIXES {
        if rest.starts_with(prefix) {
            let mut end = pos + prefix.len();
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            // Strip trailing dot if it's sentence punctuation
            while end > pos + prefix.len() && bytes[end - 1] == b'.' {
                end -= 1;
            }
            if end - (pos + prefix.len()) >= min_tail {
                return Some(end);
            }
        }
    }

    None
}

fn match_otp_after_keyword(s: &str, pos: usize) -> Option<(usize, usize)> {
    const KEYWORDS: &[&str] = &[
        "验证码",
        "校验码",
        "动态码",
        "安全码",
        "verification code",
        "security code",
        "one-time code",
        "one time code",
        "passcode",
        "otp",
    ];
    let rest = &s[pos..];
    let kw_len = KEYWORDS.iter().find_map(|kw| {
        if kw.is_ascii() {
            if !is_boundary_before(s, pos) {
                return None;
            }
            if rest.len() >= kw.len()
                && rest.is_char_boundary(kw.len())
                && rest[..kw.len()].eq_ignore_ascii_case(kw)
            {
                let after = pos + kw.len();
                if after < s.len() && s.as_bytes()[after].is_ascii_alphanumeric() {
                    return None;
                }
                return Some(kw.len());
            }
            None
        } else if rest.starts_with(kw) {
            Some(kw.len())
        } else {
            None
        }
    })?;

    // Scan up to 16 bytes of connective/punctuation after keyword for a 4..=8 digit code.
    let mut cur = pos + kw_len;
    let limit = (cur + 24).min(s.len());
    while cur < limit {
        let ch = s[cur..].chars().next()?;
        if ch.is_ascii_digit() {
            let digit_start = cur;
            let mut digit_end = cur;
            while digit_end < s.len() && s.as_bytes()[digit_end].is_ascii_digit() {
                digit_end += 1;
            }
            let digits = digit_end - digit_start;
            // Ensure not part of a longer number or alphanumeric identifier
            let next_ok = digit_end == s.len() || !s.as_bytes()[digit_end].is_ascii_alphanumeric();
            if (4..=8).contains(&digits) && next_ok {
                return Some((digit_start, digit_end));
            }
            return None;
        }
        // Only allow benign connector words/punctuation between keyword and code
        if ch.is_whitespace()
            || matches!(
                ch,
                ':' | '：' | '=' | '-' | '—' | '【' | '】' | '[' | ']' | '(' | ')' | '是' | '为'
            )
        {
            cur += ch.len_utf8();
            continue;
        }
        // Allow short English connector "is "
        if s[cur..].len() >= 3
            && s[cur..].is_char_boundary(3)
            && s[cur..cur + 3].eq_ignore_ascii_case("is ")
        {
            cur += 3;
            continue;
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_api_keys_tokens_jwt_and_db_urls() {
        let sample = "\
OPENAI_API_KEY=sk-proj-1234567890abcdef1234567890abcdef
ANTHROPIC_KEY=sk-ant-api03-abcdef1234567890abcdef123456
GITHUB=ghp_1234567890abcdefghij1234567890abcd
Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U
DB=postgres://admin:s3cr3tPass@db.internal:5432/prod?sslmode=require
AWS=AKIAIOSFODNN7EXAMPLE
";
        let out = redact_secrets(sample);
        assert!(!out.contains("sk-proj-"));
        assert!(!out.contains("sk-ant-"));
        assert!(!out.contains("ghp_1234"));
        assert!(!out.contains("eyJhbGci"));
        assert!(!out.contains("s3cr3tPass"));
        assert!(!out.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(out.contains("OPENAI_API_KEY=[REDACTED_SECRET]"));
        assert!(out.contains("Authorization: Bearer [REDACTED_SECRET]"));
        assert!(out.contains("DB=[REDACTED_SECRET]"));
    }

    #[test]
    fn redacts_otp_and_preserves_normal_text() {
        assert_eq!(
            redact_secrets("您的登录验证码为：482910，5分钟内有效"),
            "您的登录验证码为：[REDACTED_SECRET]，5分钟内有效"
        );
        assert_eq!(
            redact_secrets("Your verification code is 739201."),
            "Your verification code is [REDACTED_SECRET]."
        );
        // Normal text, port numbers, and URLs without credentials must stay untouched
        let normal =
            "Server listening on http://localhost:8080 and postgres://localhost/dev (issue #12345)";
        assert_eq!(redact_secrets(normal), normal);
    }
}
