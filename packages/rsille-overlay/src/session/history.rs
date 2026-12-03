//! A scrollback viewport independent of the grid used by live overlays.
use std::io::{self, Write};

const MAX_HISTORY_CELLS: usize = 256 * 1024;

pub(super) struct History {
    parser: vt100::Parser,
    // The physical terminal may still show the previous position while a
    // burst of wheel reports is being decoded.
    painted: usize,
    session_alt: bool,
    capacity: usize,
}

impl History {
    pub(super) fn new(rows: u16, cols: u16, session_alt: bool) -> Option<Self> {
        let (rows, cols) = crate::screen::dimensions(rows, cols)?;
        let capacity = 1000.min(MAX_HISTORY_CELLS / usize::from(cols.get()));
        Some(Self {
            parser: vt100::Parser::new(rows, cols, capacity),
            capacity,
            painted: 0,
            session_alt,
        })
    }

    pub(super) fn resize(&mut self, rows: u16, cols: u16) -> bool {
        let Some((rows, cols)) = crate::screen::dimensions(rows, cols) else {
            return false;
        };
        if self.capacity * usize::from(cols.get()) > MAX_HISTORY_CELLS {
            return false;
        }
        self.bottom();
        self.parser.set_size(rows, cols);
        true
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub(super) fn browsing(&self) -> bool {
        self.parser.screen().scrollback() != 0
    }

    pub(super) fn changed(&self) -> bool {
        self.parser.screen().scrollback() != self.painted
    }

    pub(super) fn painted(&self) -> bool {
        self.painted != 0
    }

    pub(super) fn scroll(&mut self, direction: i8) {
        let current = self.parser.screen().scrollback();
        self.parser.screen_mut().set_scrollback(if direction < 0 {
            current.saturating_add(3)
        } else {
            current.saturating_sub(3)
        });
    }

    pub(super) fn bottom(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
    }

    // Return to the physical live screen before relaying any child bytes.
    // Keep the logical scroll offset so background output can advance it.
    pub(super) fn uncover(
        &mut self,
        out: &mut impl Write,
        live: Option<&crate::Screen>,
    ) -> io::Result<()> {
        if !self.painted() {
            return Ok(());
        }
        if self.session_alt {
            let offset = self.parser.screen().scrollback();
            self.bottom();
            let grid = live.map_or(self.parser.screen(), crate::Screen::grid);
            out.write_all(grid.contents_formatted().as_bytes())?;
            self.parser.screen_mut().set_scrollback(offset);
        } else {
            out.write_all(b"\x1b[?1049l")?;
            if !self.parser.screen().hide_cursor() {
                out.write_all(b"\x1b[?25h")?;
            }
        }
        self.painted = 0;
        Ok(())
    }

    pub(super) fn present(
        &mut self,
        out: &mut impl Write,
        live: Option<&crate::Screen>,
    ) -> io::Result<()> {
        let offset = self.parser.screen().scrollback();
        if self.painted == offset {
            return Ok(());
        }
        if offset == 0 {
            return self.uncover(out, live);
        }
        if !self.session_alt && !self.painted() {
            out.write_all(b"\x1b[?1049h")?;
        }
        self.painted = offset;
        // Position each row explicitly. contents_formatted() would also
        // restore the *live* cursor, possibly printing its last cell here.
        let screen = self.parser.screen();
        out.write_all(b"\x1b[?25l\x1b[0m\x1b[2J")?;
        let (_, cols) = screen.size();
        for (index, row) in screen.rows_formatted(0, cols.get()).enumerate() {
            write!(out, "\x1b[{};1H\x1b[0m{row}", index + 1)?;
        }
        Ok(())
    }
}
