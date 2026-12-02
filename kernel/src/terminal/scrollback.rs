//! Fixed-capacity line history for the kernel and shell console.
//! Each cell packs the byte in bits 0..7 and the VGA-compatible color in 8..15.

pub const HISTORY_LINES: usize = 128;
pub const HISTORY_COLS: usize = 160;

#[derive(Clone, Copy)]
pub struct Scrollback<const LINES: usize, const COLS: usize> {
    cells: [[u16; COLS]; LINES],
    lengths: [usize; LINES],
    oldest: u64,
    current: u64,
    view_back: usize,
}

impl<const LINES: usize, const COLS: usize> Scrollback<LINES, COLS> {
    pub const fn new() -> Self {
        Self {
            cells: [[0; COLS]; LINES],
            lengths: [0; LINES],
            oldest: 0,
            current: 0,
            view_back: 0,
        }
    }

    pub fn put(&mut self, col: usize, byte: u8, color: u8) {
        if col >= COLS { return; }
        let idx = self.current as usize % LINES;
        self.cells[idx][col] = byte as u16 | ((color as u16) << 8);
        self.lengths[idx] = self.lengths[idx].max(col + 1);
    }

    pub fn newline(&mut self) {
        self.current = self.current.saturating_add(1);
        if self.current.saturating_sub(self.oldest) >= LINES as u64 {
            self.oldest = self.current - (LINES as u64 - 1);
        }
        let idx = self.current as usize % LINES;
        self.cells[idx].fill(0);
        self.lengths[idx] = 0;
        // Keep the user's visible historical anchor stable as output arrives.
        if self.view_back != 0 {
            self.view_back = self.view_back.saturating_add(1).min(LINES - 1);
        }
    }

    pub fn page_up(&mut self, rows: usize) -> bool {
        let max_back = self.current.saturating_sub(self.oldest) as usize;
        let next = self.view_back.saturating_add(rows.max(1)).min(max_back);
        let changed = next != self.view_back;
        self.view_back = next;
        changed
    }

    pub fn page_down(&mut self, rows: usize) -> bool {
        let next = self.view_back.saturating_sub(rows.max(1));
        let changed = next != self.view_back;
        self.view_back = next;
        changed
    }

    pub fn end(&mut self) -> bool {
        let changed = self.view_back != 0;
        self.view_back = 0;
        changed
    }

    pub fn is_live(&self) -> bool { self.view_back == 0 }

    /// Return visible line storage; `None` denotes a leading blank row.
    pub fn visible_line(&self, row: usize, rows: usize) -> Option<(&[u16; COLS], usize)> {
        if rows == 0 || row >= rows { return None; }
        let available_end = self.current.saturating_sub(self.view_back as u64);
        let available = available_end.saturating_sub(self.oldest).saturating_add(1) as usize;
        let displayed = available.min(rows);
        let leading = rows - displayed;
        if row < leading { return None; }
        let first = available_end + 1 - displayed as u64;
        let line = first + (row - leading) as u64;
        let idx = line as usize % LINES;
        Some((&self.cells[idx], self.lengths[idx]))
    }
}

impl<const LINES: usize, const COLS: usize> Default for Scrollback<LINES, COLS> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::Scrollback;

    #[test]
    fn page_navigation_keeps_history_anchor_while_new_lines_arrive() {
        let mut h = Scrollback::<4, 8>::new();
        for b in b"one\ntwo\nthree\nfour\nfive" {
            if *b == b'\n' { h.newline(); } else { h.put(0, *b, 7); }
        }
        assert!(h.page_up(2));
        assert!(!h.is_live());
        let before = h.visible_line(2, 3).unwrap().0[0] as u8;
        h.newline();
        h.put(0, b'x', 7);
        let after = h.visible_line(2, 3).unwrap().0[0] as u8;
        assert_eq!(before, after);
    }

    #[test]
    fn history_wraps_without_returning_overwritten_lines() {
        let mut h = Scrollback::<3, 4>::new();
        for ch in b"a\nb\nc\nd" {
            if *ch == b'\n' { h.newline(); } else { h.put(0, *ch, 7); }
        }
        assert!(h.page_up(99));
        let line = h.visible_line(1, 2).unwrap().0[0] as u8;
        assert_eq!(line, b'b');
    }

    #[test]
    fn end_returns_to_live_view() {
        let mut h = Scrollback::<8, 4>::new();
        h.newline();
        assert!(h.page_up(1));
        assert!(h.end());
        assert!(h.is_live());
        assert!(!h.page_down(1));
    }
}
