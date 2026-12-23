//! Player files: counts how many times the game has been started, in a file of the
//! player's own (SPEC 17.5), and draws the count.
//!
//! Options (in a browser, the page's query string: `?app-id=other&bug-at=30`):
//!   --app-id <id>      names the player's folder, in place of the title
//!   --bug-at <tick>    saves a bug report at this tick
//!   --panic-at <tick>  panics at this tick
//!   --bench            prints the time to write and read 64 KiB of player files

use voidlith::prelude::*;

#[derive(Clone)]
struct Visits {
    count: u32,
    #[cfg(feature = "bugs")]
    bug_at: Option<u64>,
    panic_at: Option<u64>,
}

fn say(line: &str) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&line.into());
    #[cfg(not(target_arch = "wasm32"))]
    println!("{line}");
}

#[cfg(not(target_arch = "wasm32"))]
fn options() -> Vec<String> {
    std::env::args().skip(1).collect()
}

#[cfg(target_arch = "wasm32")]
fn options() -> Vec<String> {
    let search = web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default();
    search.trim_start_matches('?').split('&').filter(|p| !p.is_empty()).flat_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        [format!("--{key}"), value.to_string()]
    }).collect()
}

fn value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).filter(|v| !v.is_empty()).cloned()
}

fn bench(files: &voidlith::UserFiles) {
    let bytes: Vec<u8> = (0..64 * 1024).map(|i| (i * 31 % 251) as u8).collect();
    let start = web_time::Instant::now();
    files.write("bench.bin", &bytes).expect("write the bench file");
    let back = files.read("bench.bin").expect("read the bench file");
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(back.as_deref(), Some(&bytes[..]), "the bench file comes back whole");
    files.remove("bench.bin").expect("remove the bench file");
    say(&format!("player_files: 64 KiB round trip {ms:.2} ms"));
}

impl Visits {
    fn init(ctx: &mut Ctx) -> Visits {
        let args = options();
        let files = ctx.user_files();
        let before = match files.read("visits.txt") {
            Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).trim().parse().unwrap_or(0),
            Ok(None) => 0,
            Err(why) => {
                say(&format!("player_files: cannot read visits.txt: {why}"));
                0
            }
        };
        let count = before + 1;
        if let Err(why) = files.write("visits.txt", count.to_string().as_bytes()) {
            say(&format!("player_files: cannot write visits.txt: {why}"));
        }
        say(&format!("player_files: visits {count}"));
        if args.iter().any(|a| a == "--bench") {
            bench(files);
        }
        let tick = |flag: &str| value(&args, flag).and_then(|v| v.parse().ok());
        Visits {
            count,
            #[cfg(feature = "bugs")]
            bug_at: tick("--bug-at"),
            panic_at: tick("--panic-at"),
        }
    }
}

impl Game for Visits {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        #[cfg(feature = "bugs")]
        if self.bug_at == Some(tick) {
            ctx.save_bug_report();
        }
        assert_ne!(self.panic_at, Some(tick), "player_files was asked to panic at tick {tick}");
    }

    fn draw(&self, frame: &mut Frame) {
        frame.text(Vec2::new(-76.0, -41.0), &format!("VISITS {}", self.count), Color::WHITE, 0);
    }
}

fn main() {
    let args = options();
    let mut cfg = Config::new("player_files").pixel_art(160, 90);
    #[cfg(feature = "bugs")]
    {
        cfg = cfg.bugs(10);
    }
    if let Some(id) = value(&args, "--app-id") {
        cfg = cfg.app_id(id);
    }
    if let Err(e) = voidlith::run(cfg, Visits::init) {
        eprintln!("player_files failed: {e}");
        std::process::exit(1);
    }
}
