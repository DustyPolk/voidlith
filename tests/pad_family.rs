//! Pad family classification & inline Rich Text button-icon hints (SPEC.md section 16.1, 8.9).

use voidlith::assets::{SpriteSheet, Tag};
use voidlith::gfx::font::{Align, FontId};
use voidlith::gfx::frame::StackStr;
use voidlith::gfx::rich_text::RichTextStyle;
use voidlith::headless::{Headless, HeadlessGame};
use voidlith::input::{InputDevice, PadAxis, PadButton, PadFamily};
use voidlith::prelude::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn solid_icon(gfx: &mut Renderer, w: u32, h: u32, rgba: [u8; 4]) -> Sprite {
    let mut px = vec![0u8; (w * h * 4) as usize];
    for chunk in px.chunks_exact_mut(4) {
        chunk.copy_from_slice(&rgba);
    }
    gfx.add_sprite(w, h, &px, None, (0, 0)).unwrap()
}

fn tag(name: &str, frame: usize) -> Tag {
    Tag { name: name.into(), from: frame, to: frame, ..Default::default() }
}

fn build_button_sheet(gfx: &mut Renderer) -> SpriteSheet {
    let frames = vec![
        solid_icon(gfx, 6, 6, [0, 255, 0, 255]),     // 0: xbox_a (green)
        solid_icon(gfx, 6, 6, [0, 200, 255, 255]),   // 1: xbox_x (cyan)
        solid_icon(gfx, 6, 6, [40, 120, 255, 255]),  // 2: ps_cross (blue)
        solid_icon(gfx, 6, 6, [255, 40, 220, 255]),  // 3: ps_square (magenta)
        solid_icon(gfx, 6, 6, [255, 230, 0, 255]),   // 4: key_space (yellow)
    ];
    SpriteSheet {
        frames,
        durations_ms: vec![100; 5],
        tags: vec![
            tag("xbox_a", 0),
            tag("xbox_x", 1),
            tag("ps_cross", 2),
            tag("ps_square", 3),
            tag("key_space", 4),
        ],
        size: (6, 6),
        ..Default::default()
    }
}

#[derive(Clone)]
struct HintGame {
    font: FontId,
}

impl HintGame {
    fn init(ctx: &mut Ctx) -> Self {
        let font = ctx.gfx.small_font();
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);
        ctx.input.bind("dig", [Key::J]);
        ctx.input.bind("dig", [PadButton::West]);
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind_pad_axis("move", PadAxis::LeftX);

        let sheet = build_button_sheet(ctx.gfx);
        let sheet_id = ctx.assets.add_sheet("buttons", sheet);
        ctx.set_button_icons(sheet_id).unwrap();
        HintGame { font }
    }
}

impl Game for HintGame {
    fn update(&mut self, _ctx: &mut Ctx) {}

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(80.0, 24.0));
        frame.ui_hint_box(self.font, Vec2::new(6.0, 10.0), 148.0, Align::Left, "{jump} JUMP  {dig} DIG", RichTextStyle::new());
    }
}

fn count_pixels(px: &[u8], pred: impl Fn(u8, u8, u8) -> bool) -> usize {
    px.chunks_exact(4).filter(|c| pred(c[0], c[1], c[2])).count()
}

#[test]
fn headless_game_hint_draws_distinct_inline_button_pictures_per_pad_family() {
    let mut cfg = Config::new("pad-family-icons");
    cfg.gfx = GfxConfig { virtual_size: (160, 48), guard: 8, max_sprites: 512, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, HintGame::init).unwrap();

    // 1. Xbox pad -> green (A) + cyan (X) 6x6 icons drawn inline through Rich Text.
    h.engine.input.set_pad_family(0, PadFamily::Xbox);
    h.engine.input.set_pad_button(PadButton::South, true);
    assert_eq!(h.engine.input.hint("{jump} JUMP  {dig} DIG"), "{icon:xbox_south} JUMP  {icon:xbox_west} DIG");
    h.step();
    let (_, _, xbox_px) = h.read_output();
    let xbox_green = count_pixels(&xbox_px, |r, g, b| g > 200 && r < 40 && b < 40);
    let xbox_cyan = count_pixels(&xbox_px, |r, g, b| r < 40 && g > 160 && b > 200);
    let xbox_blue = count_pixels(&xbox_px, |r, g, b| r < 80 && g > 80 && g < 160 && b > 200);
    let xbox_magenta = count_pixels(&xbox_px, |r, g, b| r > 200 && g < 80 && b > 180);
    assert_eq!(xbox_green, 36, "expected 6x6 green Xbox A icon");
    assert_eq!(xbox_cyan, 36, "expected 6x6 cyan Xbox X icon");
    assert_eq!((xbox_blue, xbox_magenta), (0, 0));

    // 2. Switch to PlayStation pad -> blue (Cross) + magenta (Square) 6x6 icons drawn instead.
    h.engine.input.set_pad_family(0, PadFamily::PlayStation);
    assert_eq!(h.engine.input.hint("{jump} JUMP  {dig} DIG"), "{icon:playstation_south} JUMP  {icon:playstation_west} DIG");
    h.step();
    let (_, _, ps_px) = h.read_output();
    let ps_green = count_pixels(&ps_px, |r, g, b| g > 200 && r < 40 && b < 40);
    let ps_blue = count_pixels(&ps_px, |r, g, b| r < 80 && g > 80 && g < 160 && b > 200);
    let ps_magenta = count_pixels(&ps_px, |r, g, b| r > 200 && g < 80 && b > 180);
    assert_eq!(ps_green, 0, "Xbox icon must disappear on PlayStation");
    assert_eq!(ps_blue, 36, "expected 6x6 blue PlayStation Cross icon");
    assert_eq!(ps_magenta, 36, "expected 6x6 magenta PlayStation Square icon");
    assert_ne!(xbox_px, ps_px, "switching pad family must produce distinct rendered pixels");

    // 3. Switch to Nintendo pad (no Nintendo tags in sheet) -> clean textual fallback ("B JUMP  Y DIG").
    h.engine.input.set_pad_family(0, PadFamily::Nintendo);
    assert_eq!(h.engine.input.hint("{jump} JUMP  {dig} DIG"), "B JUMP  Y DIG");
    h.step();
    let (_, _, nin_px) = h.read_output();
    let nin_colored = count_pixels(&nin_px, |r, g, b| (r as i32 - g as i32).abs() > 40 || (g as i32 - b as i32).abs() > 40);
    let nin_white = count_pixels(&nin_px, |r, g, b| r > 200 && g > 200 && b > 200);
    assert_eq!(nin_colored, 0, "unregistered family must not draw another family's icon");
    assert!(nin_white >= 40, "expected white fallback glyphs for Nintendo labels, got {nin_white}");

    // 4. Switch to Keyboard -> yellow Spacebar icon + white 'J' text.
    h.engine.input.set_key(Key::Space, true);
    assert_eq!(h.engine.input.hint("{jump} JUMP  {dig} DIG"), "{icon:key_space} JUMP  J DIG");
    h.step();
    let (_, _, kb_px) = h.read_output();
    let kb_yellow = count_pixels(&kb_px, |r, g, b| r > 200 && g > 190 && b < 40);
    assert_eq!(kb_yellow, 36, "expected 6x6 yellow key_space icon on keyboard");

    // 5. Clear button icons -> PlayStation reverts to pure white text ("CROSS JUMP  SQUARE DIG").
    h.engine.clear_button_icons();
    h.engine.input.set_pad_family(0, PadFamily::PlayStation);
    h.engine.input.set_device(InputDevice::Gamepad);
    assert_eq!(h.engine.input.hint("{jump} JUMP  {dig} DIG"), "CROSS JUMP  SQUARE DIG");
    h.step();
    let (_, _, plain_px) = h.read_output();
    let plain_colored = count_pixels(&plain_px, |r, g, b| (r as i32 - g as i32).abs() > 40 || (g as i32 - b as i32).abs() > 40);
    let plain_white = count_pixels(&plain_px, |r, g, b| r > 200 && g > 200 && b > 200);
    assert_eq!(plain_colored, 0, "clearing button icons must remove all inline button pictures");
    assert!(plain_white > nin_white, "PlayStation textual fallback ('CROSS'/'SQUARE') draws more glyphs than Nintendo ('B'/'Y')");
}

#[test]
fn steady_state_hint_formatting_and_drawing_allocate_zero_heap_bytes() {
    let mut h = Headless::new(GfxConfig { virtual_size: (160, 48), max_sprites: 512, ..Default::default() }, 1).unwrap();
    let font = h.renderer.small_font();
    let sheet = build_button_sheet(&mut h.renderer);
    let icons = h.renderer.set_button_icons(&sheet).unwrap();

    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);
    input.bind_axis("move", Key::A, Key::D);
    input.bind_pad_axis("move", PadAxis::LeftX);
    input.set_button_icons(icons);

    let template = "{color:#ffd080}{jump}{/} JUMP  {dig} DIG  {move} MOVE";
    let mut buf = StackStr::<256>::new();

    // Warm-up frame
    {
        input.set_pad_family(0, PadFamily::PlayStation);
        input.set_device(InputDevice::Gamepad);
        let _ = h.renderer.measure_hint(&input, font, 140.0, template);
        let mut f = h.renderer.begin_frame().with_input(&input);
        f.camera(Vec2::new(80.0, 24.0));
        f.hint_box(font, Vec2::new(4.0, 4.0), 140.0, Align::Left, template, RichTextStyle::new().unlit());
        f.ui_hint_box(font, Vec2::new(4.0, 20.0), 140.0, Align::Left, template, RichTextStyle::new());
    }
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..20usize {
        let family = match i % 4 {
            0 => PadFamily::classify(Some(0x054C), "DualSense Wireless Controller"),
            1 => PadFamily::classify(Some(0x045E), "Xbox Wireless Controller"),
            2 => PadFamily::classify(Some(0x057E), "Nintendo Switch Pro Controller"),
            _ => PadFamily::classify(None, "Generic USB Gamepad"),
        };
        input.set_pad_family(0, family);
        input.set_device(if i % 5 == 0 { InputDevice::Keyboard } else { InputDevice::Gamepad });

        let formatted = input.hint_into(template, &mut buf);
        let _m1 = h.renderer.measure_rich_text(font, 140.0, formatted);
        let _m2 = h.renderer.measure_hint(&input, font, 140.0, template);

        let mut f = h.renderer.begin_frame().with_input(&input);
        f.camera(Vec2::new(80.0, 24.0));
        f.hint_box(font, Vec2::new(4.0, 4.0), 140.0, Align::Left, template, RichTextStyle::new().unlit());
        f.ui_hint_box(font, Vec2::new(4.0, 20.0), 140.0, Align::Left, template, RichTextStyle::new());
        let p0_line = f.input().player(0).hint_into(template, &mut buf);
        f.ui_rich_text_box(font, Vec2::new(4.0, 32.0), 140.0, Align::Left, p0_line, RichTextStyle::new());
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "steady-state hint formatting and drawing allocated {} times", after - before);
}

#[test]
fn set_button_icons_rejects_invalid_sheet_without_clobbering_previous_icons() {
    let mut h = Headless::new(GfxConfig { virtual_size: (64, 36), max_sprites: 128, ..Default::default() }, 1).unwrap();
    let good = build_button_sheet(&mut h.renderer);
    let set = h.renderer.set_button_icons(&good).unwrap();
    assert_eq!(set.count(), 5);

    // Out-of-bounds tag frame is rejected without losing previously registered icons.
    let bad_frame = SpriteSheet {
        frames: vec![],
        tags: vec![tag("xbox_south", 2)],
        ..Default::default()
    };
    assert!(h.renderer.set_button_icons(&bad_frame).is_err());

    // Unknown atlas sprite is rejected without losing previously registered icons.
    let bad_sprite = SpriteSheet {
        frames: vec![Sprite(9999)],
        tags: vec![tag("ps_cross", 0)],
        ..Default::default()
    };
    assert!(h.renderer.set_button_icons(&bad_sprite).is_err());

    // Previously registered xbox_south icon still measures as 1 icon (width 6), not literal "{icon:xbox_south}".
    let font = h.renderer.small_font();
    let m = h.renderer.measure_rich_text(font, 64.0, "{icon:xbox_south}");
    assert_eq!(m.visible_chars, 1);
    assert_eq!(m.size.x, 6.0);
}
