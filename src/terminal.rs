use vte::{Params, Parser, Perform};

const SCROLLBACK_LIMIT: usize = 10_000;

#[derive(Clone, Copy)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const WHITE: Self = Self { r: 0xcd, g: 0xd6, b: 0xf4 };
    pub const BLACK: Self = Self { r: 0x1e, g: 0x1e, b: 0x2e };
}

#[derive(Clone, Copy)]
pub struct Cell {
    pub c: char,
    pub fg: Color,
    pub bg: Color,
}

impl Default for Cell {
    fn default() -> Self {
        Self { c: ' ', fg: Color::WHITE, bg: Color::BLACK }
    }
}

#[derive(Clone)]
pub struct TerminalSnapshot {
    pub cells: Vec<Vec<Cell>>,
    pub cols: usize,
    pub rows: usize,
}

pub struct TerminalState {
    pub cells: Vec<Vec<Cell>>,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cols: usize,
    pub rows: usize,
    current_fg: Color,
    current_bg: Color,
    parser: Parser,
    scrollback: Vec<Vec<Cell>>,
    scroll_offset: usize,
}

impl TerminalState {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cells: vec![vec![Cell::default(); cols]; rows],
            cursor_x: 0,
            cursor_y: 0,
            cols,
            rows,
            current_fg: Color::WHITE,
            current_bg: Color::BLACK,
            parser: Parser::new(),
            scrollback: Vec::new(),
            scroll_offset: 0,
        }
    }

    pub fn process(&mut self, data: &[u8]) {
        self.scroll_offset = 0;
        let mut performer = Performer {
            cells: &mut self.cells,
            cursor_x: &mut self.cursor_x,
            cursor_y: &mut self.cursor_y,
            cols: self.cols,
            rows: self.rows,
            current_fg: &mut self.current_fg,
            current_bg: &mut self.current_bg,
            scrollback: &mut self.scrollback,
        };
        for &byte in data {
            self.parser.advance(&mut performer, byte);
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.cells.resize(rows, vec![Cell::default(); cols]);
        for row in &mut self.cells {
            row.resize(cols, Cell::default());
        }
        self.cursor_x = self.cursor_x.min(cols.saturating_sub(1));
        self.cursor_y = self.cursor_y.min(rows.saturating_sub(1));
        self.scroll_offset = self.scroll_offset.min(self.scrollback.len());
    }

    pub fn scroll_by(&mut self, delta: isize) {
        if delta > 0 {
            self.scroll_offset = (self.scroll_offset + delta as usize).min(self.scrollback.len());
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub((-delta) as usize);
        }
    }

    pub fn snapshot(&self) -> TerminalSnapshot {
        let n = self.scroll_offset.min(self.scrollback.len()).min(self.rows);
        let cells = if n == 0 {
            self.cells.clone()
        } else {
            let scrollback_start = self.scrollback.len() - n;
            self.scrollback[scrollback_start..]
                .iter()
                .chain(self.cells[..(self.rows - n)].iter())
                .cloned()
                .collect()
        };
        TerminalSnapshot { cells, cols: self.cols, rows: self.rows }
    }
}

struct Performer<'a> {
    cells: &'a mut Vec<Vec<Cell>>,
    cursor_x: &'a mut usize,
    cursor_y: &'a mut usize,
    cols: usize,
    rows: usize,
    current_fg: &'a mut Color,
    current_bg: &'a mut Color,
    scrollback: &'a mut Vec<Vec<Cell>>,
}

impl Performer<'_> {
    fn scroll_up(&mut self) {
        self.scrollback.push(self.cells[0].clone());
        if self.scrollback.len() > SCROLLBACK_LIMIT {
            self.scrollback.remove(0);
        }
        self.cells.rotate_left(1);
        if let Some(last_row) = self.cells.last_mut() {
            last_row.iter_mut().for_each(|cell| *cell = Cell::default());
        }
    }

    fn advance_cursor(&mut self) {
        *self.cursor_x += 1;
        if *self.cursor_x >= self.cols {
            *self.cursor_x = 0;
            *self.cursor_y += 1;
            if *self.cursor_y >= self.rows {
                self.scroll_up();
                *self.cursor_y = self.rows - 1;
            }
        }
    }

    fn newline(&mut self) {
        *self.cursor_y += 1;
        if *self.cursor_y >= self.rows {
            self.scroll_up();
            *self.cursor_y = self.rows - 1;
        }
    }

    fn apply_sgr(&mut self, params: &Params) {
        let values: Vec<u16> = params.iter().map(|p| p[0]).collect();
        let mut i = 0;
        while i < values.len() {
            match values[i] {
                0 => {
                    *self.current_fg = Color::WHITE;
                    *self.current_bg = Color::BLACK;
                }
                30 => *self.current_fg = ansi_color(0),
                31 => *self.current_fg = ansi_color(1),
                32 => *self.current_fg = ansi_color(2),
                33 => *self.current_fg = ansi_color(3),
                34 => *self.current_fg = ansi_color(4),
                35 => *self.current_fg = ansi_color(5),
                36 => *self.current_fg = ansi_color(6),
                37 => *self.current_fg = ansi_color(7),
                39 => *self.current_fg = Color::WHITE,
                40 => *self.current_bg = ansi_color(0),
                41 => *self.current_bg = ansi_color(1),
                42 => *self.current_bg = ansi_color(2),
                43 => *self.current_bg = ansi_color(3),
                44 => *self.current_bg = ansi_color(4),
                45 => *self.current_bg = ansi_color(5),
                46 => *self.current_bg = ansi_color(6),
                47 => *self.current_bg = ansi_color(7),
                49 => *self.current_bg = Color::BLACK,
                90 => *self.current_fg = ansi_bright(0),
                91 => *self.current_fg = ansi_bright(1),
                92 => *self.current_fg = ansi_bright(2),
                93 => *self.current_fg = ansi_bright(3),
                94 => *self.current_fg = ansi_bright(4),
                95 => *self.current_fg = ansi_bright(5),
                96 => *self.current_fg = ansi_bright(6),
                97 => *self.current_fg = ansi_bright(7),
                38 if values.get(i + 1) == Some(&2) && i + 4 < values.len() => {
                    *self.current_fg = Color { r: values[i+2] as u8, g: values[i+3] as u8, b: values[i+4] as u8 };
                    i += 4;
                }
                48 if values.get(i + 1) == Some(&2) && i + 4 < values.len() => {
                    *self.current_bg = Color { r: values[i+2] as u8, g: values[i+3] as u8, b: values[i+4] as u8 };
                    i += 4;
                }
                _ => {}
            }
            i += 1;
        }
    }
}

impl Perform for Performer<'_> {
    fn print(&mut self, c: char) {
        if *self.cursor_y < self.rows && *self.cursor_x < self.cols {
            self.cells[*self.cursor_y][*self.cursor_x] = Cell { c, fg: *self.current_fg, bg: *self.current_bg };
        }
        self.advance_cursor();
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => *self.cursor_x = 0,
            0x08 => *self.cursor_x = self.cursor_x.saturating_sub(1),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, _intermediates: &[u8], _ignore: bool, action: char) {
        let first = params.iter().next().and_then(|p| p.first().copied()).unwrap_or(0);
        let second = params.iter().nth(1).and_then(|p| p.first().copied()).unwrap_or(0);
        match action {
            'm' => self.apply_sgr(params),
            'H' | 'f' => {
                *self.cursor_y = (first as usize).saturating_sub(1).min(self.rows - 1);
                *self.cursor_x = (second as usize).saturating_sub(1).min(self.cols - 1);
            }
            'A' => *self.cursor_y = self.cursor_y.saturating_sub(first.max(1) as usize),
            'B' => *self.cursor_y = (*self.cursor_y + first.max(1) as usize).min(self.rows - 1),
            'C' => *self.cursor_x = (*self.cursor_x + first.max(1) as usize).min(self.cols - 1),
            'D' => *self.cursor_x = self.cursor_x.saturating_sub(first.max(1) as usize),
            'G' => *self.cursor_x = (first as usize).saturating_sub(1).min(self.cols - 1),
            'J' => {
                match first {
                    0 => {
                        for x in *self.cursor_x..self.cols {
                            self.cells[*self.cursor_y][x] = Cell::default();
                        }
                        for y in (*self.cursor_y + 1)..self.rows {
                            self.cells[y].iter_mut().for_each(|c| *c = Cell::default());
                        }
                    }
                    2 | 3 => {
                        for row in self.cells.iter_mut() {
                            row.iter_mut().for_each(|c| *c = Cell::default());
                        }
                    }
                    _ => {}
                }
            }
            'K' => {
                match first {
                    0 => {
                        for x in *self.cursor_x..self.cols {
                            self.cells[*self.cursor_y][x] = Cell::default();
                        }
                    }
                    1 => {
                        for x in 0..=*self.cursor_x {
                            self.cells[*self.cursor_y][x] = Cell::default();
                        }
                    }
                    2 => {
                        for x in 0..self.cols {
                            self.cells[*self.cursor_y][x] = Cell::default();
                        }
                    }
                    _ => {}
                }
            }
            'P' => {
                let n = first.max(1) as usize;
                let row = &mut self.cells[*self.cursor_y];
                let end = self.cols;
                row.drain(*self.cursor_x..(*self.cursor_x + n).min(end));
                row.resize(end, Cell::default());
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, _params: &[&[u8]], _bell_terminated: bool) {}
    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, _byte: u8) {}
}

fn ansi_color(n: u8) -> Color {
    const COLORS: [(u8, u8, u8); 8] = [
        (0x1e, 0x1e, 0x2e),
        (0xf3, 0x8b, 0xa8),
        (0xa6, 0xe3, 0xa1),
        (0xf9, 0xe2, 0xaf),
        (0x89, 0xb4, 0xfa),
        (0xf5, 0xc2, 0xe7),
        (0x94, 0xe2, 0xd8),
        (0xba, 0xc2, 0xde),
    ];
    let (r, g, b) = COLORS[n as usize % 8];
    Color { r, g, b }
}

fn ansi_bright(n: u8) -> Color {
    const BRIGHT: [(u8, u8, u8); 8] = [
        (0x58, 0x5b, 0x70),
        (0xf3, 0x8b, 0xa8),
        (0xa6, 0xe3, 0xa1),
        (0xf9, 0xe2, 0xaf),
        (0x89, 0xb4, 0xfa),
        (0xf5, 0xc2, 0xe7),
        (0x94, 0xe2, 0xd8),
        (0xcd, 0xd6, 0xf4),
    ];
    let (r, g, b) = BRIGHT[n as usize % 8];
    Color { r, g, b }
}
