//! Recovery codes (beta slice 4, decision 16): ten per account, each usable once to set a
//! new password. A code is `yapp_r_` and 16 characters of Crockford's base32 (80 random
//! bits), shown in groups of four for reading aloud (`yapp_r_7KQ2-M9XD-…`). Read
//! leniently: in any case, with or without the prefix, dashes or spaces, and with the
//! letters people confuse for digits (O for 0, I and L for 1).

/// Prefix of every recovery code.
pub const PREFIX: &str = "yapp_r_";

/// How many characters follow the prefix.
pub const LEN: usize = 16;

/// How many codes an account gets at a time.
pub const COUNT: usize = 10;

/// Crockford's base32: no I, L, O or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The code for 80 random bits, in its stored form (`yapp_r_` and 16 characters).
pub fn from_bytes(bytes: [u8; 10]) -> String {
    let mut bits: u128 = 0;
    for b in bytes {
        bits = (bits << 8) | u128::from(b);
    }
    let mut out = String::with_capacity(PREFIX.len() + LEN);
    out.push_str(PREFIX);
    for i in (0..LEN).rev() {
        let index = usize::try_from((bits >> (i * 5)) & 0x1f).unwrap_or(0);
        out.push(char::from(ALPHABET[index]));
    }
    out
}

/// A code as typed, in its stored form; `None` if it can't be one.
pub fn canonical(input: &str) -> Option<String> {
    let input = input.trim();
    let rest = match input.get(..PREFIX.len()) {
        Some(head) if head.eq_ignore_ascii_case(PREFIX) => &input[PREFIX.len()..],
        _ => input,
    };
    let mut out = String::with_capacity(PREFIX.len() + LEN);
    out.push_str(PREFIX);
    let mut n = 0;
    for c in rest.chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c if c.is_ascii() && ALPHABET.contains(&(c as u8)) => c,
            _ => return None,
        };
        out.push(c);
        n += 1;
    }
    (n == LEN).then_some(out)
}

/// A stored code as people read it: in groups of four.
pub fn shown(code: &str) -> String {
    let rest = code.strip_prefix(PREFIX).unwrap_or(code);
    let groups: Vec<String> = rest
        .as_bytes()
        .chunks(4)
        .map(|g| String::from_utf8_lossy(g).into_owned())
        .collect();
    format!("{PREFIX}{}", groups.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_the_prefix_and_sixteen_characters() {
        let code = from_bytes([0xff; 10]);
        assert_eq!(code, "yapp_r_ZZZZZZZZZZZZZZZZ");
        assert_eq!(from_bytes([0; 10]), "yapp_r_0000000000000000");
        let code = from_bytes([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(code.len(), PREFIX.len() + LEN);
        assert_eq!(canonical(&code).as_deref(), Some(code.as_str()));
    }

    #[test]
    fn a_code_is_read_however_it_is_typed() {
        let code = "yapp_r_7KQ2M9XD0A1BC3EF";
        assert_eq!(shown(code), "yapp_r_7KQ2-M9XD-0A1B-C3EF");
        for typed in [
            "yapp_r_7KQ2-M9XD-0A1B-C3EF",
            "  YAPP_R_7kq2 m9xd 0a1b c3ef ",
            "7KQ2-M9XD-0A1B-C3EF",
            "7kq2m9xdOa1bc3ef",
            "7KQ2M9XD0AIBC3EF",
            "7KQ2M9XD0ALBC3EF",
        ] {
            assert_eq!(canonical(typed).as_deref(), Some(code), "{typed}");
        }
        for bad in [
            "",
            "yapp_r_",
            "7KQ2M9XD0A1BC3E",
            "7KQ2M9XD0A1BC3EFG",
            "7KQ2M9XD0A1BC3EU",
            "yapp_s_7KQ2M9XD0A1BC3EF",
        ] {
            assert_eq!(canonical(bad), None, "{bad}");
        }
    }
}
