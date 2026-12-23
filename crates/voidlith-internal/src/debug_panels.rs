//! The frame-time graph and the error panel, drawn on the debug layer while `show_stats` is on
//! (SPEC 18).

use crate::color::Color;
use crate::error_sink::ErrorSink;
use crate::gfx::frame::StackStr;
use crate::gfx::{FontId, Frame};
use crate::input::MouseButton;
use crate::tuning::WidgetRect;
use glam::Vec2;
use voidlith_sim::time_ring::TimeRing;

/// Frames the graph shows, one column each.
pub const GRAPH_FRAMES: usize = 240;
/// Lines the error panel lists; the rest are counted.
pub const PANEL_LINES: usize = 8;
/// Characters of a line the panel shows: its source, a space and the message. Longer ones
/// keep their beginning and their end.
const LINE_CHARS: usize = 88;
/// What an over-long line keeps of its end; the rest is its beginning, and ".." between.
const LINE_TAIL: usize = 28;
const SOURCES: [&str; 4] = ["ASSET", "SCRIPT", "TUNE", "SHADER"];

/// Window height of the graph's plot, in debug pixels (times `debug_scale`).
const PLOT_ROWS: f32 = 20.0;
/// Milliseconds a column as tall as the plot stands for. Slower frames are cut off there.
const TOP_MS: f32 = 40.0;
const LINE_MS: f32 = 1000.0 / 60.0;
const ROW: f32 = 10.0;

fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::rgb8(r, g, b)
}

const BACK: [u8; 3] = [22, 24, 32];
const CPU: [u8; 3] = [92, 168, 232];
const GPU: [u8; 3] = [250, 170, 70];
const BUDGET: [u8; 3] = [236, 238, 244];
const MESSAGE: [u8; 3] = [255, 150, 120];
const TITLE: [u8; 3] = [250, 214, 120];
const BUTTON: [u8; 3] = [58, 62, 84];

/// The last `GRAPH_FRAMES` samples of the two series the graph draws, oldest first, copied
/// out of their rings because the frame borrows the renderer that owns one of them.
pub struct GraphSeries {
    cpu: [f32; GRAPH_FRAMES],
    cpu_len: usize,
    gpu: [f32; GRAPH_FRAMES],
    gpu_len: usize,
}

impl GraphSeries {
    pub fn collect(cpu: &TimeRing, gpu: &TimeRing) -> GraphSeries {
        let mut s = GraphSeries { cpu: [0.0; GRAPH_FRAMES], cpu_len: 0, gpu: [0.0; GRAPH_FRAMES], gpu_len: 0 };
        for (to, from) in s.cpu.iter_mut().zip(cpu.recent(GRAPH_FRAMES)) {
            *to = from;
            s.cpu_len += 1;
        }
        for (to, from) in s.gpu.iter_mut().zip(gpu.recent(GRAPH_FRAMES)) {
            *to = from;
            s.gpu_len += 1;
        }
        s
    }

    fn cpu(&self) -> &[f32] {
        &self.cpu[..self.cpu_len]
    }

    fn gpu(&self) -> &[f32] {
        &self.gpu[..self.gpu_len]
    }
}

fn draw_bars(frame: &mut Frame, floor_left: Vec2, series: &[f32], plot_h: f32, col_w: f32, color: Color) {
    let first = GRAPH_FRAMES - series.len();
    // A sample above zero is at least one pixel tall, so a fast GPU still shows.
    let height = |ms: f32| if ms > 0.0 { (ms.min(TOP_MS) / TOP_MS * plot_h).round().max(1.0) } else { 0.0 };
    let mut i = 0;
    while i < series.len() {
        let h = height(series[i]);
        let mut j = i + 1;
        while j < series.len() && height(series[j]) == h {
            j += 1;
        }
        let x = floor_left.x + (first + i) as f32 * col_w;
        frame.debug_rect(Vec2::new(x, floor_left.y - h), Vec2::new((j - i) as f32 * col_w, h), color);
        i = j;
    }
}

/// Draws the graph with its top-left corner at `at` (window pixels) and returns the window
/// pixel below it. CPU frame time and GPU time of the last `GRAPH_FRAMES` frames, a bar of
/// each in a column, with a line at 16.7 ms.
pub fn draw_frame_graph(frame: &mut Frame, font: FontId, at: Vec2, series: &GraphSeries) -> f32 {
    let (back, cpu, gpu, budget) = (rgb(BACK), rgb(CPU), rgb(GPU), rgb(BUDGET));
    let s = frame.debug_scale() as f32;
    let (plot_h, col_w) = (PLOT_ROWS * s, s);
    let (width, header) = (GRAPH_FRAMES as f32 * col_w + 2.0 * s, ROW * s);
    let height = header + plot_h + s;
    frame.debug_rect(at, Vec2::new(width, height), back);
    let text = Vec2::new(at.x + s, at.y + (ROW - 7.0) * 0.5 * s);
    let after = frame.debug_text(font, text, "CPU", cpu);
    frame.debug_text(font, Vec2::new(text.x + after + 4.0 * s, text.y), "GPU", gpu);
    let floor = Vec2::new(at.x + s, at.y + header + plot_h);
    draw_bars(frame, floor, series.cpu(), plot_h, col_w, cpu);
    draw_bars(frame, floor, series.gpu(), plot_h, col_w, gpu);
    let line_y = floor.y - (LINE_MS / TOP_MS * plot_h).round();
    frame.debug_rect(Vec2::new(floor.x, line_y), Vec2::new(GRAPH_FRAMES as f32 * col_w, s.max(1.0)), budget);
    let label = frame.debug_text_ink_width(font, "16.7MS");
    frame.debug_text(font, Vec2::new(at.x + width - label - 2.0 * s, text.y), "16.7MS", budget);
    at.y + height
}

/// The uncleared lines to draw, copied out of the sinks before the frame is begun.
pub struct Lines {
    text: [StackStr<{ LINE_CHARS + 8 }>; PANEL_LINES],
    shown: usize,
    total: usize,
}

impl Lines {
    pub fn new() -> Lines {
        Lines { text: [StackStr::new(); PANEL_LINES], shown: 0, total: 0 }
    }
}

impl Lines {
    /// The lines as drawn, and a last one that counts the rest when there are more.
    pub fn to_strings(&self) -> Vec<String> {
        let mut out: Vec<String> = self.text[..self.shown].iter().map(|l| l.as_str().to_string()).collect();
        if self.total > self.shown {
            out.push(format!("+{} MORE", self.total - self.shown));
        }
        out
    }
}

/// What the error panel has been told to hide: one mark per sink, and where its button was
/// drawn last. Clearing moves each mark to the end of its sink and takes nothing out of it,
/// so a game or a test that drains the sinks itself sees what it always saw.
#[derive(Default)]
pub struct ErrorPanel {
    marks: [u64; SOURCES.len()],
    pub button: Option<WidgetRect>,
}

impl ErrorPanel {
    /// Reads what each sink holds past its mark: the first `PANEL_LINES`, and the count.
    pub fn gather(&self, sinks: [&ErrorSink; SOURCES.len()], out: &mut Lines) {
        *out = Lines::new();
        for ((sink, mark), name) in sinks.into_iter().zip(self.marks).zip(SOURCES) {
            for message in sink.since(mark) {
                out.total += 1;
                if out.shown == PANEL_LINES {
                    continue;
                }
                let line = &mut out.text[out.shown];
                out.shown += 1;
                let first = message.lines().next().unwrap_or("");
                let all = name.chars().chain(std::iter::once(' ')).chain(first.chars());
                let n = name.chars().count() + 1 + first.chars().count();
                let elide = n > LINE_CHARS;
                let (keep, skip_to) = (LINE_CHARS - LINE_TAIL - 2, n - LINE_TAIL);
                for (i, c) in all.enumerate() {
                    let c = if c.is_control() { ' ' } else { c };
                    if !elide || i < keep || i >= skip_to {
                        line.push(c);
                    } else if i == keep {
                        line.push('.');
                        line.push('.');
                    }
                }
            }
        }
    }

    /// Hides everything the sinks hold now.
    pub fn clear(&mut self, sinks: [&ErrorSink; SOURCES.len()]) {
        for (mark, sink) in self.marks.iter_mut().zip(sinks) {
            *mark = sink.pushed();
        }
        self.button = None;
    }

    /// Whether the left button went down on the button this frame; the press is then the
    /// panel's, and the game does not see it.
    pub fn take_click(&self, input: &mut crate::input::Input) -> bool {
        let Some(button) = self.button else { return false };
        let hit = input.frame_pressed(MouseButton::Left) && button.contains(input.mouse_window);
        if hit {
            input.withhold(MouseButton::Left);
        }
        hit
    }

    /// Draws the panel with its top-left corner at `at` and remembers where its button is.
    pub fn draw(&mut self, frame: &mut Frame, font: FontId, at: Vec2, lines: &Lines) {
        self.button = None;
        if lines.total == 0 {
            return;
        }
        let (back, message, title, button_back, budget) = (rgb(BACK), rgb(MESSAGE), rgb(TITLE), rgb(BUTTON), rgb(BUDGET));
        let s = frame.debug_scale() as f32;
        let mut head = StackStr::<24>::new();
        let _ = std::fmt::Write::write_fmt(&mut head, format_args!("ERRORS {}", lines.total));
        let more = lines.total - lines.shown;
        let mut tail = StackStr::<24>::new();
        let _ = std::fmt::Write::write_fmt(&mut tail, format_args!("+{more} MORE"));
        let button_w = frame.debug_text_ink_width(font, "clear") + 6.0 * s;
        let mut width = frame.debug_text_ink_width(font, head.as_str()) + button_w + 12.0 * s;
        for line in &lines.text[..lines.shown] {
            width = width.max(frame.debug_text_ink_width(font, line.as_str()));
        }
        width += 4.0 * s;
        let rows = 1 + lines.shown + (more > 0) as usize;
        frame.debug_rect(at, Vec2::new(width, rows as f32 * ROW * s), back);
        let pad = (ROW - 7.0) * 0.5 * s;
        frame.debug_text(font, Vec2::new(at.x + 2.0 * s, at.y + pad), head.as_str(), title);
        let button = WidgetRect { min: Vec2::new(at.x + width - button_w - s, at.y + s), size: Vec2::new(button_w, (ROW - 2.0) * s) };
        frame.debug_rect(button.min, button.size, button_back);
        frame.debug_text(font, Vec2::new(button.min.x + 3.0 * s, at.y + pad), "clear", budget);
        self.button = Some(button);
        let mut y = at.y + ROW * s;
        for line in &lines.text[..lines.shown] {
            frame.debug_text(font, Vec2::new(at.x + 2.0 * s, y + pad), line.as_str(), message);
            y += ROW * s;
        }
        if more > 0 {
            frame.debug_text(font, Vec2::new(at.x + 2.0 * s, y + pad), tail.as_str(), title);
        }
    }
}
