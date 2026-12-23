#[path = "../examples/hourglass/main.rs"]
#[allow(dead_code)]
mod hourglass;

use hourglass::journey::opening_card_ticks;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use std::collections::HashSet;

const CARD_TOP: u32 = 70;
const CARD_BOTTOM: u32 = 100;
const FADE_FROM: u64 = 230;
const TITLE_INK: (i32, i32, i32) = (255, 209, 102);

fn title_ink(h: &HeadlessGame<hourglass::Hourglass>) -> (usize, Option<(u32, u32)>) {
    let (w, _, px) = h.engine.renderer.read_final();
    let mut n = 0;
    let mut span: Option<(u32, u32)> = None;
    for y in CARD_TOP..CARD_BOTTOM {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let (r, g, b) = (px[i] as i32, px[i + 1] as i32, px[i + 2] as i32);
            if (r, g, b) == TITLE_INK {
                n += 1;
                span = Some(span.map_or((x, x), |(a, z)| (a.min(x), z.max(x))));
            }
        }
    }
    (n, span)
}

fn at_tick(h: &mut HeadlessGame<hourglass::Hourglass>, tick: u64) {
    let since = h.engine.game.journey.since;
    h.step_until(400, |e| e.game.stage.tick - since >= tick);
}

#[test]
fn opening_card_fades_instead_of_unwriting() {
    assert_eq!(opening_card_ticks(), 270, "the card keeps the length the Clifftop autopilot waits for");
    let mut h = hourglass::headless_at(None, 1, false).unwrap();
    at_tick(&mut h, FADE_FROM);
    let (full, full_span) = title_ink(&h);
    h.save_final("target/shots/83a/card_fade_0.png").unwrap();
    assert!(full > 100, "the card is on screen before it fades: {full}");

    at_tick(&mut h, FADE_FROM + 20);
    let (mid, mid_span) = title_ink(&h);
    h.save_final("target/shots/83a/card_fade_1.png").unwrap();
    let ratio = mid as f32 / full as f32;
    assert!((0.35..=0.65).contains(&ratio), "half way through, {mid} of {full} is {ratio}");
    let ((a, z), (b, y)) = (full_span.unwrap(), mid_span.unwrap());
    assert!(b <= a + 2 && y + 2 >= z, "every letter is still there, the first and the last: {mid_span:?} against {full_span:?}");

    at_tick(&mut h, opening_card_ticks() - 1);
    let (last, _) = title_ink(&h);
    h.save_final("target/shots/83a/card_fade_2.png").unwrap();
    assert!(last * 10 < full, "at the end almost nothing is left: {last} of {full}");

    at_tick(&mut h, opening_card_ticks());
    assert_eq!(title_ink(&h).0, 0, "the card is gone when the autopilot's wait ends");
}

fn title_ink_in_world(h: &HeadlessGame<hourglass::Hourglass>, card_top: i32) -> HashSet<IVec2> {
    let r = &h.engine.renderer;
    let (w, hgt, px) = r.read_final();
    let tl = (r.last_origin + Vec2::splat(r.cfg.guard as f32)).round().as_ivec2();
    let mut ink = HashSet::new();
    for y in 0..hgt {
        if !(card_top + CARD_TOP as i32..card_top + CARD_BOTTOM as i32).contains(&(tl.y + y as i32)) {
            continue;
        }
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if (px[i] as i32, px[i + 1] as i32, px[i + 2] as i32) == TITLE_INK {
                ink.insert(tl + IVec2::new(x as i32, y as i32));
            }
        }
    }
    ink
}

#[test]
fn opening_card_holds_still_while_the_player_walks() {
    let mut h = hourglass::headless_at(None, 1, false).unwrap();
    at_tick(&mut h, 200);
    h.engine.input.set_key(Key::D, true);
    at_tick(&mut h, FADE_FROM + 1);
    let card = h.engine.game.journey.fading_card_at.expect("the fading card stands where its fade began");
    let card_top = card.y.round() as i32;
    let (mut kept, mut pairs) = (0.0, 0);
    let mut steps: Vec<(u8, usize, usize)> = vec![];
    let mut prev: Option<(u8, HashSet<IVec2>)> = None;
    while h.engine.game.stage.tick - h.engine.game.journey.since < opening_card_ticks() - 2 {
        assert_eq!(h.engine.game.journey.fading_card_at, Some(card), "the card stays put as the camera moves");
        let faded = h.engine.game.stage.tick - h.engine.game.journey.since - FADE_FROM;
        let alpha = ((1.0 - faded as f32 / (opening_card_ticks() - FADE_FROM) as f32) * 255.0) as u8 as f32 / 255.0;
        let level = (0..16u8).filter(|m| alpha > (*m as f32 + 0.5) / 16.0).count() as u8;
        let ink = title_ink_in_world(&h, card_top);
        match steps.last_mut() {
            Some((o, lo, hi)) if *o == level => (*lo, *hi) = ((*lo).min(ink.len()), (*hi).max(ink.len())),
            _ => steps.push((level, ink.len(), ink.len())),
        }
        if let Some((o, p)) = &prev
            && *o == level
            && p.len() > 40
        {
            kept += p.intersection(&ink).count() as f32 / p.len() as f32;
            pairs += 1;
        }
        prev = Some((level, ink));
        h.step();
    }
    let kept = kept / pairs as f32;
    assert!(kept > 0.85, "at one opacity the lit pixels stay lit from frame to frame: {kept} over {pairs} pairs");
    for pair in steps.windows(2) {
        assert!(pair[1].2 < pair[0].1.max(1), "ink falls from one opacity step to the next: {steps:?}");
    }
}
