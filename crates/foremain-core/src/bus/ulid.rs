//! Event IDs: ULIDs, 48 bits of milliseconds then 80 random bits, written as
//! 26 Crockford base32 characters. IDs sort by time as strings.

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The ULID for `ms` milliseconds since the epoch and 10 random bytes.
/// Milliseconds beyond 48 bits are truncated, as in the Go implementation.
pub fn new_id(ms: u64, random: [u8; 10]) -> String {
    let mut b = [0u8; 16];
    b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
    b[6..].copy_from_slice(&random);
    let n = u128::from_be_bytes(b);
    // 26 digits hold 130 bits: two leading zero bits, then the 128 bits.
    (0..26)
        .map(|d| {
            let shift = 125 - 5 * d;
            char::from(CROCKFORD[usize::try_from((n >> shift) & 31).unwrap_or(0)])
        })
        .collect()
}

/// Whether `s` is a 26-character ULID.
pub fn valid_id(s: &str) -> bool {
    s.len() == 26 && s.as_bytes()[0] <= b'7' && s.bytes().all(|c| CROCKFORD.contains(&c))
}

/// The milliseconds encoded in a ULID.
pub fn id_ms(id: &str) -> Option<u64> {
    if !valid_id(id) {
        return None;
    }
    let mut ms = 0u64;
    // The first 10 characters carry 50 bits; the top 2 are zero.
    for c in id.bytes().take(10) {
        let v = CROCKFORD.iter().position(|&x| x == c)?;
        ms = (ms << 5) | u64::try_from(v).ok()?;
    }
    Some(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_order() {
        let base = 1_794_405_727_000u64;
        let ids: Vec<String> = (0..50).map(|i| new_id(base + i, [0xA5; 10])).collect();
        for (i, id) in ids.iter().enumerate() {
            assert!(valid_id(id), "{id}");
            assert_eq!(id_ms(id), Some(base + i as u64));
        }
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(sorted, ids);
        assert!(!valid_id("legacy-0123") && !valid_id("8ZZZZZZZZZZZZZZZZZZZZZZZZZ"));
    }

    #[test]
    fn known_vector() {
        // All-zero randomness: the time part, then sixteen zeros.
        assert_eq!(new_id(0, [0; 10]), "00000000000000000000000000");
        assert_eq!(new_id(1, [0; 10]), "00000000010000000000000000");
        assert_eq!(new_id(0, [0xFF; 10]), "0000000000ZZZZZZZZZZZZZZZZ");
    }
}
