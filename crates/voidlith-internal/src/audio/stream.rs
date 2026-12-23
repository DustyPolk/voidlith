//! Streams: sounds that are decoded while they play (SPEC.md section 16.2).
//!
//! A stream has two ends, joined by a lock-free ring of half a second of frames at the
//! sound's own rate. The decoding end fills the ring, on the feeder thread or on the
//! game thread. The `StreamEnd` reads from it, inside a mixer voice on the audio thread.
//!
//! The ring carries the sound's frames in the order one play goes through them. With S
//! the sound's frames and `start`, `end` and `looped` the play's span, the ring is the
//! sequence P:
//!
//! - P[j] = S[j] for j below `end`.
//! - Looped: P[end + m] = S[start + m mod (end - start)], so past `end` P repeats every round.
//! - Not looped: P[end] = S[end - 1], the last frame once more, and nothing after it.
//!
//! Streaming depends only on the `ogg` feature (no OS audio device or `cpal` required).

#[cfg(feature = "ogg")]
pub use on::{Feeder, StreamEnd};
#[cfg(feature = "ogg")]
pub(crate) use on::{Feed, Track, load};

#[cfg(not(feature = "ogg"))]
pub use off::{Feeder, StreamEnd};
#[cfg(not(feature = "ogg"))]
pub(crate) use off::{Feed, Track, load};

#[cfg(feature = "ogg")]
mod on {
    use super::super::mixer::{Frames, ReadyPlay, VoiceSource};
    use super::super::{Command, Play, Sound, SoundInner, Span, StreamedSound, VoiceId};
    use voidlith_sound::ogg::Reader;
    pub(crate) use voidlith_sound::ogg::Track;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    #[cfg(not(target_arch = "wasm32"))]
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering::Relaxed;

    const MAX_CACHED_LOOP_FRAMES: usize = 4096;

    pub(crate) fn load(bytes: &[u8]) -> Result<Sound, String> {
        let track = Track::open(bytes)?;
        let (rate, channels, frames) = (track.rate(), track.channels(), track.frames());
        Ok(Sound {
            inner: SoundInner::Streamed(Arc::new(StreamedSound {
                rate,
                channels,
                frames,
                track: Arc::new(track),
                damage_reported: AtomicBool::new(false),
            })),
        })
    }

    /// The mixer's end of one stream: the ring's reading side, the last two frames taken
    /// from it, and how many frames the voice has moved on that are not taken yet.
    ///
    /// There is one for each play of a streamed sound. `Feeder::play` makes it and pairs it
    /// with the streamed sound inside [`Command::Play`].
    pub struct StreamEnd {
        ring: rtrb::Consumer<f32>,
        channels: usize,
        last_two_taken: [[f32; 2]; 2],
        moved_not_taken: usize,
    }

    impl std::fmt::Debug for StreamEnd {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("StreamEnd").field("waiting", &(self.ring.slots() / self.channels)).field("moved_not_taken", &self.moved_not_taken).finish()
        }
    }

    impl StreamEnd {
        #[inline(always)]
        pub(crate) fn block<R>(&mut self, voice_at: usize, mix: impl FnOnce(&mut Ring<'_>) -> R) -> R {
            let channels = self.channels;
            // This end alone takes frames, so what `slots` counted is still there.
            let chunk = self.ring.read_chunk(self.ring.slots());
            let (rest, more) = chunk.as_ref().map_or((&[][..], &[][..]), |chunk| chunk.as_slices());
            let mut ring = Ring { rest, more, channels, pairs_in_rest: (rest.len() / channels).saturating_sub(1), pair: self.last_two_taken, ahead_of_voice: self.moved_not_taken.wrapping_sub(voice_at), at: self.moved_not_taken };
            let result = mix(&mut ring);
            let taken = ring.at.min((rest.len() + more.len()) / channels);
            if let (Some(a), Some(b)) = (ring.frame(taken), ring.frame(taken + 1)) {
                self.last_two_taken = [a, b];
            }
            self.moved_not_taken = ring.at - taken;
            if let Ok(chunk) = chunk {
                chunk.commit(taken * channels);
            }
            result
        }

        pub(crate) fn orphaned(&self) -> bool {
            // In this order: once the other end is gone the ring gets no fuller.
            self.ring.is_abandoned() && self.ring.is_empty()
        }
    }

    pub(crate) struct Ring<'a> {
        rest: &'a [f32],
        more: &'a [f32],
        channels: usize,
        pairs_in_rest: usize,
        pair: [[f32; 2]; 2],
        ahead_of_voice: usize,
        at: usize,
    }

    impl Ring<'_> {
        fn frame(&self, index: usize) -> Option<[f32; 2]> {
            let channels = self.channels;
            let side = |run: &[f32], frame: usize| run.get(frame * channels..(frame + 1) * channels).map(|frame| [frame[0], frame[channels - 1]]);
            match index.checked_sub(2) {
                None => Some(self.pair[index]),
                Some(index) => side(self.rest, index).or_else(|| side(self.more, index - self.rest.len() / channels)),
            }
        }

        #[cold]
        fn pair_at_an_edge(&self, index: usize) -> Option<[[f32; 2]; 2]> {
            Some([self.frame(index)?, self.frame(index + 1)?])
        }
    }

    impl Frames for Ring<'_> {
        #[inline(always)]
        fn pair(&mut self, at: usize, _next: usize) -> Option<[[f32; 2]; 2]> {
            let channels = self.channels;
            let index = at.wrapping_add(self.ahead_of_voice);
            let first = index.wrapping_sub(2);
            if first < self.pairs_in_rest {
                let two = &self.rest[first * channels..(first + 2) * channels];
                Some([[two[0], two[channels - 1]], [two[channels], two[2 * channels - 1]]])
            } else {
                self.pair_at_an_edge(index)
            }
        }

        #[inline(always)]
        fn looped(&mut self, loop_frames: usize) {
            self.ahead_of_voice = self.ahead_of_voice.wrapping_add(loop_frames);
        }

        #[inline(always)]
        fn stopped_at(&mut self, at: usize) {
            self.at = at.wrapping_add(self.ahead_of_voice);
        }
    }

    struct Feeding {
        sound: Arc<StreamedSound>,
        reader: Reader,
        ring: rtrb::Producer<f32>,
        channels: usize,
        span: Span,
        at: usize,
        lap: Option<Box<[f32]>>,
        lap_at: usize,
        last: [f32; 2],
        tail_sent: bool,
        damage_checked: bool,
    }

    impl Feeding {
        fn open(sound: &Arc<StreamedSound>, span: Span) -> (StreamEnd, Feeding) {
            let track = &sound.track;
            let channels = track.channels();
            let ring_frames = (track.rate() as usize / 2).max(2);
            let primed_frames = ring_frames / 2;
            let (ring, consumer) = rtrb::RingBuffer::new(ring_frames * channels);
            let mut reader = Reader::new(track.clone());
            let lap = (span.looped && span.end - span.start <= MAX_CACHED_LOOP_FRAMES).then(|| {
                let mut lap = vec![0.0; (span.end - span.start) * channels];
                reader.restart_at(span.start);
                reader.read(&mut lap);
                reader.restart_at(0);
                lap.into_boxed_slice()
            });
            let mut feeding =
                Feeding { sound: sound.clone(), reader, ring, channels, span, at: 0, lap, lap_at: 0, last: [0.0; 2], tail_sent: false, damage_checked: false };
            feeding.fill(primed_frames);
            (StreamEnd { ring: consumer, channels, last_two_taken: [[0.0; 2]; 2], moved_not_taken: 2 }, feeding)
        }

        fn fill(&mut self, most: usize) {
            let (channels, span) = (self.channels, self.span);
            let mut room = (self.ring.slots() / channels).min(most);
            while room > 0 {
                if self.at < span.end {
                    let run = room.min(span.end - self.at);
                    let Ok(mut chunk) = self.ring.write_chunk(run * channels) else { return };
                    let (first, second) = chunk.as_mut_slices();
                    self.reader.read(first);
                    self.reader.read(second);
                    let last = if second.is_empty() { &first[first.len() - channels..] } else { &second[second.len() - channels..] };
                    self.last = [last[0], last[channels - 1]];
                    chunk.commit_all();
                    self.at += run;
                    room -= run;
                } else if !span.looped {
                    if !self.tail_sent && self.ring.push_entire_slice(&self.last[..channels]).is_ok() {
                        self.tail_sent = true;
                    }
                    break;
                } else if let Some(lap) = &self.lap {
                    let run = (room * channels).min(lap.len() - self.lap_at);
                    if self.ring.push_entire_slice(&lap[self.lap_at..self.lap_at + run]).is_err() {
                        return;
                    }
                    self.lap_at = (self.lap_at + run) % lap.len();
                    room -= run / channels;
                } else {
                    self.reader.restart_at(span.start);
                    self.at = span.start;
                }
            }
            if let (Some((frame, why)), false) = (self.reader.damage(), self.damage_checked) {
                self.damage_checked = true;
                if !self.sound.damage_reported.swap(true, Relaxed) {
                    eprintln!("voidlith: a streamed sound is damaged at frame {frame} ({why}); it is silent there");
                }
            }
        }
    }

    /// Decodes for the streams of one mixer. `Audio` has one for its connection. A test
    /// or a tool that drives a bare `Mixer` owns one itself:
    ///
    /// ```ignore
    /// let mut feeder = Feeder::new();
    /// mixer.apply(feeder.play(id, play));
    /// loop {
    ///     feeder.fill();
    ///     mixer.render(&mut out);
    /// }
    /// ```
    ///
    /// `play` and `fill` take and free memory. `Mixer::apply` and `Mixer::render` do not.
    #[derive(Default)]
    pub struct Feeder {
        feedings: Vec<Feeding>,
    }

    impl Feeder {
        pub fn new() -> Feeder {
            Feeder::default()
        }

        /// Builds a [`Command::Play`] for `play`: a streamed sound gets its ring made and
        /// primed with its first quarter second, with the decoding end kept here and its
        /// [`StreamEnd`] paired inside the command. A sound already decoded in memory needs
        /// no stream and leaves this feeder untouched.
        pub fn play(&mut self, id: VoiceId, play: Play) -> Command {
            prepare_play(id, play, |feeding| self.feedings.push(feeding))
        }

        /// Tops every ring up, after forgetting the streams whose voices have ended.
        pub fn fill(&mut self) {
            self.feedings.retain(|feeding| !feeding.ring.is_abandoned());
            for feeding in &mut self.feedings {
                feeding.fill(usize::MAX);
            }
        }

        /// How many streams this decodes for.
        pub fn streams(&self) -> usize {
            self.feedings.len()
        }
    }

    fn prepare_play(id: VoiceId, play: Play, keep: impl FnOnce(Feeding)) -> Command {
        let span = play.span();
        let source = match &play.sound.inner {
            SoundInner::Streamed(streamed) => {
                let (stream, feeding) = Feeding::open(streamed, span);
                keep(feeding);
                VoiceSource::Streamed { sound: streamed.clone(), stream }
            }
            SoundInner::Decoded(decoded) => VoiceSource::Decoded(decoded.clone()),
            SoundInner::Chip(tone) => VoiceSource::Chip(*tone),
            SoundInner::Song(score) => VoiceSource::Song(score.clone()),
        };
        Command::Play { id, play: ReadyPlay::from_parts(&play, source) }
    }

    pub(crate) struct Feed {
        on_game_thread: Feeder,
        #[cfg(not(target_arch = "wasm32"))]
        threaded: bool,
        #[cfg(not(target_arch = "wasm32"))]
        thread: Option<FeederThread>,
    }

    impl Feed {
        pub(crate) fn new(threaded: bool) -> Feed {
            #[cfg(target_arch = "wasm32")]
            let _ = threaded;
            Feed {
                on_game_thread: Feeder::new(),
                #[cfg(not(target_arch = "wasm32"))]
                threaded,
                #[cfg(not(target_arch = "wasm32"))]
                thread: None,
            }
        }

        pub(crate) fn play(&mut self, id: VoiceId, play: Play) -> Command {
            prepare_play(id, play, |feeding| {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if self.threaded && self.thread.is_none() {
                        match FeederThread::start() {
                            Ok(thread) => self.thread = Some(thread),
                            Err(e) => {
                                eprintln!("voidlith: the thread that decodes streamed sounds could not be started ({e}); the game's thread decodes them");
                                self.threaded = false;
                            }
                        }
                    }
                    if let Some(thread) = &self.thread {
                        thread.send(feeding);
                        return;
                    }
                }
                self.on_game_thread.feedings.push(feeding);
            })
        }

        pub(crate) fn update(&mut self) {
            self.on_game_thread.fill();
        }

        pub(crate) fn streams(&self) -> usize {
            #[cfg(not(target_arch = "wasm32"))]
            let there = self.thread.as_ref().map_or(0, |thread| thread.streams.load(Relaxed));
            #[cfg(target_arch = "wasm32")]
            let there = 0;
            self.on_game_thread.streams() + there
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    struct FeederThread {
        feedings: Option<std::sync::mpsc::Sender<Feeding>>,
        streams: Arc<AtomicUsize>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl FeederThread {
        const FILL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

        fn start() -> std::io::Result<FeederThread> {
            use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
            let (feedings, arriving) = std::sync::mpsc::channel::<Feeding>();
            let streams = Arc::new(AtomicUsize::new(0));
            let count = streams.clone();
            let thread = std::thread::Builder::new().name("voidlith-stream".into()).spawn(move || {
                let mut feeder = Feeder::new();
                loop {
                    let arrived = if feeder.feedings.is_empty() { arriving.recv().map_err(|_| Disconnected) } else { arriving.recv_timeout(Self::FILL_INTERVAL) };
                    match arrived {
                        Ok(feeding) => feeder.feedings.push(feeding),
                        Err(Timeout) => {}
                        Err(Disconnected) => return,
                    }
                    feeder.fill();
                    count.store(feeder.streams(), Relaxed);
                }
            })?;
            Ok(FeederThread { feedings: Some(feedings), streams, thread: Some(thread) })
        }

        fn send(&self, feeding: Feeding) {
            if let Some(feedings) = &self.feedings {
                let _ = feedings.send(feeding);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl Drop for FeederThread {
        fn drop(&mut self) {
            self.feedings = None;
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    mod tests {
        use super::super::super::VoiceId;
        use super::*;
        use std::time::{Duration, Instant};

        fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(5), "waited five seconds for {what}");
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        /// The threads of this process with the feeder thread's name. Linux keeps the
        /// first 15 bytes of a thread's name, and it is what `ps -T` shows.
        #[cfg(target_os = "linux")]
        fn feeder_threads() -> usize {
            let tasks = std::fs::read_dir("/proc/self/task").unwrap();
            tasks.filter(|task| std::fs::read_to_string(task.as_ref().unwrap().path().join("comm")).is_ok_and(|name| name.trim_end() == "voidlith-stream")).count()
        }

        #[test]
        fn with_a_device_a_thread_decodes_the_streams() {
            let sound = Sound::stream_ogg(include_bytes!("../../../../tests/assets/sides.ogg")).unwrap();
            let play = || Play::new(&sound).looped(true);
            let mut feed = Feed::new(true);
            assert!(feed.thread.is_none(), "no thread before the first stream");
            #[cfg(target_os = "linux")]
            assert_eq!(feeder_threads(), 0);

            let Command::Play { play: ReadyPlay { source: VoiceSource::Streamed { mut stream, .. }, .. }, .. } = feed.play(VoiceId(1), play()) else {
                panic!("a streamed play gets a stream")
            };
            // A new thread gives itself its name, a moment after it starts.
            #[cfg(target_os = "linux")]
            wait_for("the thread to have its name", || feeder_threads() == 1);
            let full = sound.rate() as usize / 2 * sound.channels();
            assert!(stream.ring.slots() >= full / 2);
            wait_for("the thread to fill the ring", || stream.ring.slots() == full);
            wait_for("the thread to count the stream", || feed.streams() == 1);
            assert_eq!(feed.on_game_thread.streams(), 0, "the thread has the stream, not the game's thread");

            for _ in 0..20 {
                stream.block(0, |ring| {
                    assert!(ring.pair(10_000, 0).is_some());
                    ring.stopped_at(10_000);
                });
                wait_for("the thread to top the ring up", || stream.ring.slots() == full);
            }

            let second = feed.play(VoiceId(2), play());
            wait_for("the second stream", || feed.streams() == 2);
            #[cfg(target_os = "linux")]
            assert_eq!(feeder_threads(), 1);
            drop(stream);
            wait_for("the first stream to be forgotten", || feed.streams() == 1);

            drop(feed);
            // The system may list a thread for a moment after it has ended.
            #[cfg(target_os = "linux")]
            wait_for("the thread to be gone", || feeder_threads() == 0);
            drop(second);
        }
    }
}

#[cfg(not(feature = "ogg"))]
mod off {
    use super::super::mixer::Frames;
    use super::super::{Command, Play, Sound, SoundInner, VoiceId};
    use std::convert::Infallible;

    pub(crate) enum Track {}

    impl Track {
        pub(crate) fn bytes(&self) -> usize {
            match *self {}
        }
    }

    pub(crate) fn load(bytes: &[u8]) -> Result<Sound, String> {
        Sound::from_ogg(bytes)
    }

    /// The mixer's end of a stream. A build without the `ogg` feature has no streams,
    /// so there is none of these.
    #[derive(Debug)]
    pub enum StreamEnd {}

    impl StreamEnd {
        pub(crate) fn block<R>(&mut self, _voice_at: usize, _mix: impl FnOnce(&mut Ring<'_>) -> R) -> R {
            match *self {}
        }

        pub(crate) fn orphaned(&self) -> bool {
            match *self {}
        }
    }

    /// Decodes for the streams of one mixer. This build has no `ogg` feature, so every
    /// sound is already decoded in memory.
    #[derive(Default)]
    pub struct Feeder;

    impl Feeder {
        pub fn new() -> Feeder {
            Feeder
        }

        pub fn play(&mut self, id: VoiceId, play: Play) -> Command {
            match Command::play(id, play) {
                Ok(cmd) => cmd,
                Err(play) => match &play.sound.inner {
                    SoundInner::Streamed(s) => match *s.track {},
                    SoundInner::Decoded(_) | SoundInner::Chip(_) | SoundInner::Song(_) => unreachable!(),
                },
            }
        }

        pub fn fill(&mut self) {}

        pub fn streams(&self) -> usize {
            0
        }
    }

    pub(crate) struct Ring<'a>(Infallible, std::marker::PhantomData<&'a ()>);

    impl Frames for Ring<'_> {
        fn pair(&mut self, _at: usize, _next: usize) -> Option<[[f32; 2]; 2]> {
            match self.0 {}
        }

        fn looped(&mut self, _loop_frames: usize) {
            match self.0 {}
        }

        fn stopped_at(&mut self, _at: usize) {
            match self.0 {}
        }
    }

    pub(crate) struct Feed;

    impl Feed {
        pub(crate) fn new(_threaded: bool) -> Feed {
            Feed
        }

        pub(crate) fn play(&mut self, id: VoiceId, play: Play) -> Command {
            Feeder.play(id, play)
        }

        pub(crate) fn update(&mut self) {}

        pub(crate) fn streams(&self) -> usize {
            0
        }
    }
}
