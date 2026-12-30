//! NAL units in Annex B streams.

/// First `00 00 01` at or after `from` that ends before `end`, else `end`.
/// Panics if `end` is past the buffer.
pub fn find_start_code(buf: &[u8], from: usize, end: usize) -> usize {
    let b = &buf[..end];
    let mut i = from;
    while i + 2 < end {
        if b[i + 2] > 1 {
            i += 3; // neither of the next two positions can start here
        } else if b[i..i + 3] == [0, 0, 1] {
            return i;
        } else {
            i += 1;
        }
    }
    end
}

pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

#[inline]
pub fn is_vcl(t: u8) -> bool {
    (1..=5).contains(&t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_codes() {
        let b = [9u8, 0, 0, 1, 0x65, 0, 0, 0, 1, 0x41, 7];
        assert_eq!(find_start_code(&b, 0, b.len()), 1);
        assert_eq!(find_start_code(&b, 2, b.len()), 6);
        assert_eq!(find_start_code(&b, 7, b.len()), b.len());
        assert_eq!(find_start_code(&b, 0, 3), 3);
    }
}
