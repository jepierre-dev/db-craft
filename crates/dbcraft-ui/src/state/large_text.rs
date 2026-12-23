/// From this size, colors and the mark of the current statement cost more than they help: they
/// are worked out over the whole text on every frame. Measured: around here, typing with colors
/// starts to need more than the 16.7 ms of a frame at 60 Hz.
pub const LARGE_TEXT_BYTES: usize = 96 * 1024;

/// It takes going clearly below the limit to leave the simplified editor, so typing right at the
/// edge does not make the colors blink.
pub fn is_large(bytes: usize, was_large: bool) -> bool {
    let limit = if was_large {
        LARGE_TEXT_BYTES / 10 * 9
    } else {
        LARGE_TEXT_BYTES
    };
    bytes > limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_does_not_blink_while_typing_around_it() {
        assert!(!is_large(LARGE_TEXT_BYTES, false));
        assert!(is_large(LARGE_TEXT_BYTES + 1, false));
        assert!(is_large(LARGE_TEXT_BYTES - 1, true));
        assert!(!is_large(LARGE_TEXT_BYTES / 2, true));
    }
}
