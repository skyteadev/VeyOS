//! Allocation-free ANSI CSI parser shared by the graphical and recovery TTYs.

const MAX_PARAMS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnsiEvent {
    Byte(u8),
    Csi {
        params: [u16; MAX_PARAMS],
        count: u8,
        final_byte: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    Csi {
        params: [u16; MAX_PARAMS],
        count: u8,
        current: u16,
        has_digit: bool,
    },
    IgnoreCsi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnsiParser {
    state: State,
}

impl AnsiParser {
    pub const fn new() -> Self {
        Self {
            state: State::Ground,
        }
    }

    /// Feed one byte. Incomplete escape/CSI sequences remain buffered without
    /// allocation; malformed sequences are discarded through their final byte.
    pub fn feed(&mut self, byte: u8) -> Option<AnsiEvent> {
        match self.state {
            State::Ground => match byte {
                0x1b => {
                    self.state = State::Escape;
                    None
                }
                _ => Some(AnsiEvent::Byte(byte)),
            },
            State::Escape => {
                self.state = if byte == b'[' {
                    State::Csi {
                        params: [0; MAX_PARAMS],
                        count: 0,
                        current: 0,
                        has_digit: false,
                    }
                } else if byte == 0x1b {
                    State::Escape
                } else {
                    State::Ground
                };
                None
            }
            State::Csi {
                mut params,
                mut count,
                mut current,
                mut has_digit,
            } => {
                match byte {
                    b'0'..=b'9' => {
                        current = current
                            .saturating_mul(10)
                            .saturating_add((byte - b'0') as u16);
                        has_digit = true;
                        self.state = State::Csi {
                            params,
                            count,
                            current,
                            has_digit,
                        };
                        None
                    }
                    b';' => {
                        if count as usize >= MAX_PARAMS {
                            self.state = State::IgnoreCsi;
                        } else {
                            params[count as usize] = if has_digit { current } else { 0 };
                            count += 1;
                            self.state = State::Csi {
                                params,
                                count,
                                current: 0,
                                has_digit: false,
                            };
                        }
                        None
                    }
                    0x40..=0x7e => {
                        if has_digit || count > 0 {
                            if (count as usize) < MAX_PARAMS {
                                params[count as usize] = if has_digit { current } else { 0 };
                                count += 1;
                            } else {
                                self.state = State::Ground;
                                return None;
                            }
                        }
                        self.state = State::Ground;
                        Some(AnsiEvent::Csi {
                            params,
                            count,
                            final_byte: byte,
                        })
                    }
                    0x20..=0x3f => {
                        // Private/intermediate forms are outside this console's subset.
                        self.state = State::IgnoreCsi;
                        None
                    }
                    _ => {
                        self.state = State::Ground;
                        None
                    }
                }
            }
            State::IgnoreCsi => {
                if (0x40..=0x7e).contains(&byte) {
                    self.state = State::Ground;
                }
                None
            }
        }
    }

    pub fn reset(&mut self) {
        self.state = State::Ground;
    }
}

impl Default for AnsiParser {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{AnsiEvent, AnsiParser};

    #[test]
    fn preserves_incomplete_sequence_across_writes() {
        let mut p = AnsiParser::new();
        assert_eq!(p.feed(0x1b), None);
        assert_eq!(p.feed(b'['), None);
        assert_eq!(p.feed(b'3'), None);
        assert_eq!(p.feed(b'1'), None);
        assert_eq!(
            p.feed(b'm'),
            Some(AnsiEvent::Csi {
                params: [31, 0, 0, 0, 0, 0, 0, 0],
                count: 1,
                final_byte: b'm',
            })
        );
        assert_eq!(p.feed(b'X'), Some(AnsiEvent::Byte(b'X')));
    }

    #[test]
    fn parses_empty_and_trailing_parameters() {
        let mut p = AnsiParser::new();
        for b in b"\x1b[;5m" {
            p.feed(*b);
        }
        assert_eq!(p.feed(b'Z'), Some(AnsiEvent::Byte(b'Z')));
        let mut p = AnsiParser::new();
        let mut event = None;
        for b in b"\x1b[;5m" {
            event = p.feed(*b);
        }
        assert_eq!(
            event,
            Some(AnsiEvent::Csi {
                params: [0, 5, 0, 0, 0, 0, 0, 0],
                count: 2,
                final_byte: b'm'
            })
        );
    }

    #[test]
    fn malformed_and_oversized_sequences_do_not_leak_escape_bytes() {
        let mut p = AnsiParser::new();
        for b in b"\x1b[1?2m" {
            assert_eq!(p.feed(*b), None);
        }
        assert_eq!(p.feed(b'A'), Some(AnsiEvent::Byte(b'A')));
        for b in b"\x1b[1;2;3;4;5;6;7;8;9m" {
            assert_eq!(p.feed(*b), None);
        }
        assert_eq!(p.feed(b'B'), Some(AnsiEvent::Byte(b'B')));
    }

    #[test]
    fn unsupported_escape_and_reset_recover_to_plain_text() {
        let mut p = AnsiParser::new();
        p.feed(0x1b);
        p.feed(b'Q');
        assert_eq!(p.feed(b'X'), Some(AnsiEvent::Byte(b'X')));
        p.feed(0x1b);
        p.feed(b'[');
        p.reset();
        assert_eq!(p.feed(b'Y'), Some(AnsiEvent::Byte(b'Y')));
    }
}
