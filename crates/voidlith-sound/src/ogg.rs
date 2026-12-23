//! Reading Ogg Vorbis files (feature `ogg`) with `lewton`: whole, at load (`decode`), or a
//! block at a time from any frame (`Track` and `Reader`).

use lewton::VorbisError;
use lewton::audio::{PreviousWindowRight, get_decoded_sample_count, read_audio_packet_generic};
use lewton::header::{IdentHeader, SetupHeader, read_header_comment, read_header_ident, read_header_setup};
use lewton::inside_ogg::OggStreamReader;
use lewton::samples::InterleavedSamples;
use std::io::Cursor;
use std::ops::Range;
use std::sync::Arc;

const NOT_OGG: &str = "not an Ogg file";
const NO_FORMAT: &str = "it has no channels or no sample rate";
const CHAINED: &str = "it holds more than one stream end to end; save it as a single stream";
const NO_SAMPLES: &str = "it has no samples";
const PAGE_DOES_NOT_ADD_UP: &str = "the packets of a page do not add up to the frames it states";

fn bad_start(error: VorbisError) -> String {
    format!("it is not Ogg Vorbis, or its start is damaged ({error})")
}

fn damaged(error: impl Into<VorbisError>) -> String {
    format!("it is damaged ({})", error.into())
}

/// The sample rate, the channel count (1 or 2) and the samples of an Ogg Vorbis file.
pub fn decode(bytes: &[u8]) -> Result<(u32, usize, Vec<f32>), String> {
    if bytes.get(..4) != Some(b"OggS") {
        return Err(NOT_OGG.into());
    }
    let mut reader = OggStreamReader::new(Cursor::new(bytes)).map_err(bad_start)?;
    let (rate, channels) = (reader.ident_hdr.audio_sample_rate, reader.ident_hdr.audio_channels as usize);
    if rate == 0 || channels == 0 {
        return Err(NO_FORMAT.into());
    }
    let kept = channels.min(2);
    let mut samples: Vec<f32> = Vec::new();
    let stream = reader.stream_serial();
    // One packet at a time, each a few hundred to a few thousand frames, until the end.
    loop {
        let packet = reader.read_dec_packet_generic::<InterleavedSamples<f32>>().map_err(damaged)?;
        if reader.stream_serial() != stream {
            return Err(CHAINED.into());
        }
        let Some(packet) = packet else { break };
        if kept == channels {
            samples.extend_from_slice(&packet.samples);
        } else {
            for frame in packet.samples.chunks_exact(channels) {
                samples.extend_from_slice(&frame[..kept]);
            }
        }
    }
    // The encoder works in blocks, and the last one runs past the end of the sound. The
    // last page states the true length. The reader cuts the sound to it only when the
    // stream is longer than one page, so a short sound is cut here.
    if let Some(frames) = reader.get_last_absgp() {
        samples.truncate(samples.len().min((frames as usize).saturating_mul(kept)));
    }
    if samples.is_empty() {
        return Err(NO_SAMPLES.into());
    }
    Ok((rate, kept, samples))
}

/// An Ogg Vorbis file read and checked but not decoded: its headers, its audio packets,
/// and which frames of the sound each packet holds. It takes the file's size and the
/// decoder's tables, and never changes, so readers on any thread share one behind an `Arc`.
///
/// A `Reader` gives exactly `frames` frames, whatever the decoder makes of a packet: a
/// packet stands for the frames `open` counted for it and no others.
pub struct Track {
    ident: IdentHeader,
    setup: SetupHeader,
    kept_channels: usize,
    frames: usize,
    packet_bytes: Box<[u8]>,
    packets: Box<[Packet]>,
}

#[derive(Copy, Clone)]
struct Packet {
    bytes_end: u32,
    frames_end: u32,
}

const _: fn() = || {
    fn crosses_threads<T: Send + Sync>() {}
    crosses_threads::<Track>();
};

impl Track {
    /// Reads and checks a file, and decodes only the first packet of each kind and the
    /// packets of the sound's last page. What `decode` refuses for its start, its pages
    /// (one cut short, one that fails its checksum) or a second stream, this refuses in
    /// the same words. A packet whose page is whole but which does not decode is found
    /// only by decoding it, so this takes most of them: `decode` refuses the file, and a
    /// `Reader` gives silence for that packet's frames and the next packet's and says so
    /// (`Reader::damage`). Pages whose packets do not fit each other, or whose block
    /// sizes add up to another count of frames than the pages state, are silent in whole
    /// (`place`); pages that only state a count no block size gives play as `decode`
    /// plays them. Every other frame stays at its own place. If the file has another
    /// fault after such a packet, this refuses it for that fault.
    pub fn open(bytes: &[u8]) -> Result<Track, String> {
        if bytes.get(..4) != Some(b"OggS") {
            return Err(NOT_OGG.into());
        }
        let OggStreamReader { ident_hdr: ident, setup_hdr: setup, .. } = OggStreamReader::new(Cursor::new(bytes)).map_err(bad_start)?;
        if ident.audio_sample_rate == 0 || ident.audio_channels == 0 {
            return Err(NO_FORMAT.into());
        }
        let stream = OggStreamReader::new(Cursor::new(bytes)).map_err(bad_start)?;
        let serial = stream.stream_serial();
        let mut pages = stream.into_inner();

        let (mut data, mut unplaced, mut page_ends) = (Vec::new(), Vec::new(), Vec::new());
        // `get_decoded_sample_count` trusts the mode number in a packet's first byte, and
        // panics on one the file does not define. The first packet with each first byte
        // is decoded for real, which refuses such a number: at most 128 packets, in
        // practice a handful.
        let mut proven = [false; 128];
        // The count up to the last whole page, as `lewton` keeps it while it decodes.
        let mut granule: Option<u64> = None;
        loop {
            let packet = match pages.read_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => break,
                Err(e) => return Err(damaged(e)),
            };
            if packet.stream_serial() != serial {
                if packet.first_in_stream() {
                    // `decode` sees that a stream is a second one only after `lewton`
                    // has read its headers and its first two packets, so a second
                    // stream that is damaged there is refused for the damage.
                    let second = (|| -> Result<(), VorbisError> {
                        let ident = read_header_ident(&packet.data)?;
                        read_header_comment(&pages.read_packet_expected()?.data)?;
                        let setup = read_header_setup(&pages.read_packet_expected()?.data, ident.audio_channels, (ident.blocksize_0, ident.blocksize_1))?;
                        let mut overlap = PreviousWindowRight::new();
                        for _ in 0..2 {
                            let Some(packet) = pages.read_packet()? else { break };
                            read_audio_packet_generic::<InterleavedSamples<f32>>(&ident, &setup, &packet.data, &mut overlap)?;
                        }
                        Ok(())
                    })();
                    return Err(second.map_or_else(damaged, |()| CHAINED.into()));
                }
                continue;
            }
            let kind = packet.data.first().map_or(0, |byte| byte & 0x7f) as usize;
            if !proven[kind] {
                read_audio_packet_generic::<InterleavedSamples<f32>>(&ident, &setup, &packet.data, &mut PreviousWindowRight::new()).map_err(damaged)?;
                proven[kind] = true;
            }
            let length_by_its_bits = get_decoded_sample_count(&ident, &setup, &packet.data).map_err(damaged)? as u32;
            let mut frames_added = if unplaced.len() < FIRST_PACKET_WITH_FRAMES { 0 } else { u64::from(length_by_its_bits) };
            // The encoder works in blocks, and the last one runs past the end of the
            // sound: it is cut to the length the last page states.
            if let (Some(granule), true) = (granule, packet.last_in_stream()) {
                frames_added = frames_added.min(packet.absgp_page().saturating_sub(granule));
            }
            if packet.last_in_page() {
                granule = Some(packet.absgp_page());
            } else if let Some(granule) = &mut granule {
                // A page may state a count of all ones. The decoder's own count wraps
                // round there in a release build, and so does this one.
                *granule = granule.wrapping_add(frames_added);
            }
            data.extend_from_slice(&packet.data);
            let bytes_end = u32::try_from(data.len()).map_err(|_| TOO_LONG)?;
            unplaced.push(Unplaced { bytes_end, length_by_its_bits, frames_added: frames_added as u32 });
            if packet.last_in_page() {
                page_ends.push(PageEnd { last_packet: unplaced.len() - 1, granule: packet.absgp_page() });
            }
        }
        let pages = Pages(&page_ends);
        let Some(page_with_the_final_count) = pages.first_with_the_final_count() else { return Err(NO_SAMPLES.into()) };
        let refused_on_that_page = first_refused(&ident, &setup, &data, &unplaced, pages.packets(page_with_the_final_count));
        let check = PageCheck::new((1 << ident.blocksize_0, 1 << ident.blocksize_1), &unplaced, pages, page_with_the_final_count, refused_on_that_page);
        let mut packets = place(&check, &mut data)?;
        let total = packets.last().map_or(0, |last| u64::from(last.frames_end));
        // A sound of a single page is not cut above, so it is cut here.
        let frames = granule.map_or(total, |granule| total.min(granule)) as u32;
        if frames == 0 {
            return Err(NO_SAMPLES.into());
        }
        packets.truncate(packets.partition_point(|packet| packet.frames_end < frames) + 1);
        data.truncate(packets.last().map_or(0, |last| last.bytes_end as usize));
        for packet in &mut packets {
            packet.frames_end = packet.frames_end.min(frames);
        }
        let kept_channels = (ident.audio_channels as usize).min(2);
        Ok(Track { ident, setup, kept_channels, frames: frames as usize, packet_bytes: data.into(), packets: packets.into() })
    }

    /// Frames per second.
    pub fn rate(&self) -> u32 {
        self.ident.audio_sample_rate
    }

    /// 1 or 2: how many samples a `Reader` writes for a frame.
    pub fn channels(&self) -> usize {
        self.kept_channels
    }

    /// How many frames long the sound is: what `decode` gives for a file that is not
    /// damaged.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The bytes this holds: the packets and their index. The decoding tables `lewton`
    /// builds from the headers come on top, and cannot be counted from outside it.
    pub fn bytes(&self) -> usize {
        self.packet_bytes.len() + std::mem::size_of_val(&*self.packets)
    }

    fn packet(&self, index: usize) -> (&[u8], Range<usize>) {
        let before = index.checked_sub(1).map_or(Packet { bytes_end: 0, frames_end: 0 }, |before| self.packets[before]);
        let packet = self.packets[index];
        (&self.packet_bytes[before.bytes_end as usize..packet.bytes_end as usize], before.frames_end as usize..packet.frames_end as usize)
    }
}

const TOO_LONG: &str = "it is too long: over 4 GiB, or over 4,294,967,295 frames";

/// The sound's first packet only gives the second its overlap.
const FIRST_PACKET_WITH_FRAMES: usize = 1;

struct Unplaced {
    bytes_end: u32,
    /// `lewton` counts a packet's frames from its first bits alone: its block size and,
    /// in a long block, the two flags for the sizes of the blocks beside it.
    length_by_its_bits: u32,
    frames_added: u32,
}

fn bytes_of(unplaced: &[Unplaced], packets: Range<usize>) -> Range<usize> {
    let end_of = |packet: usize| unplaced[packet].bytes_end as usize;
    packets.start.checked_sub(1).map_or(0, end_of)..packets.end.checked_sub(1).map_or(0, end_of)
}

struct PageEnd {
    last_packet: usize,
    granule: u64,
}

#[derive(Copy, Clone)]
struct Pages<'a>(&'a [PageEnd]);

impl Pages<'_> {
    fn packets(self, page: usize) -> Range<usize> {
        page.checked_sub(1).map_or(0, |before| self.0[before].last_packet + 1)..self.0[page].last_packet + 1
    }

    fn frames_stated(self, page: usize) -> i64 {
        self.0[page].granule.wrapping_sub(page.checked_sub(1).map_or(0, |before| self.0[before].granule)) as i64
    }

    fn first_with_the_final_count(self) -> Option<usize> {
        self.0.iter().position(|page| page.granule == self.0[self.0.len() - 1].granule)
    }
}

/// The first of these packets that does not decode, decoded in turn from the one before
/// them as a `Reader` decodes them.
fn first_refused(ident: &IdentHeader, setup: &SetupHeader, bytes: &[u8], unplaced: &[Unplaced], these: Range<usize>) -> Option<usize> {
    let mut overlap = PreviousWindowRight::new();
    (these.start.saturating_sub(1)..these.end).find(|&packet| {
        let bytes = &bytes[bytes_of(unplaced, packet..packet + 1)];
        read_audio_packet_generic::<InterleavedSamples<f32>>(ident, setup, bytes, &mut overlap).is_err() && these.contains(&packet)
    })
}

struct Blocks {
    short: i64,
    long: i64,
    is_long: Vec<bool>,
}

impl Blocks {
    fn size(&self, packet: usize) -> i64 {
        if self.is_long[packet] { self.long } else { self.short }
    }

    fn length_step(&self) -> i64 {
        (self.long - self.short) / 4
    }

    /// The frames that end with a packet by the rule a page's count is written to: a
    /// quarter of its block and a quarter of the block before. So a block's size is in
    /// two counts, its own packet's and the next one's.
    fn counted(&self, packet: usize) -> i64 {
        packet.checked_sub(1).map_or(0, |before| (self.size(before) + self.size(packet)) / 4)
    }

    /// The frames `lewton` gives for a packet whose window flags agree with the sizes of
    /// the packets beside it. It gives the level end of a long block that a short one
    /// follows with the long block, where the page's count has it with the short one.
    fn fitting(&self, packet: usize) -> i64 {
        let Some(before) = packet.checked_sub(1) else { return 0 };
        let beside_short = |other: usize| if self.is_long[packet] && !self.is_long[other] { self.length_step() } else { 0 };
        self.size(packet) / 2 - beside_short(before) + beside_short(packet + 1)
    }
}

/// `lewton` can take a packet whose first bits were changed, at another length and with
/// no error, and refuse the packet after it or none. So the frames each page states are
/// checked against its packets' block sizes and flags, without decoding.
struct PageCheck<'a> {
    blocks: Blocks,
    unplaced: &'a [Unplaced],
    pages: Pages<'a>,
    page_with_the_final_count: usize,
    refused_on_that_page: Option<usize>,
}

struct DoubtfulPages {
    pages: Range<usize>,
    excess_frames: i64,
    fitting_frames: i64,
    packets_fit: bool,
}

impl<'a> PageCheck<'a> {
    fn new((short, long): (i64, i64), unplaced: &'a [Unplaced], pages: Pages<'a>, page_with_the_final_count: usize, refused_on_that_page: Option<usize>) -> PageCheck<'a> {
        let is_long = unplaced.iter().map(|packet| i64::from(packet.length_by_its_bits) != short / 2).collect();
        let mut check = PageCheck { blocks: Blocks { short, long, is_long }, unplaced, pages, page_with_the_final_count, refused_on_that_page };
        if check.first_packet_size_is_misread() {
            check.blocks.is_long[0] ^= true;
        }
        check
    }

    fn first_packet_size_is_misread(&self) -> bool {
        let first = self.doubtful_pages_from(0);
        self.is_odd_in_steps(first.excess_frames) && first.pages.end <= self.page_with_the_final_count
    }

    fn states_what_its_packets_add_up_to(&self, page: usize) -> bool {
        self.blocks.length_step() != 0 && page < self.page_with_the_final_count
    }

    fn excess_frames(&self, page: usize) -> i64 {
        if !self.states_what_its_packets_add_up_to(page) {
            return 0;
        }
        self.pages.packets(page).map(|packet| self.blocks.counted(packet)).sum::<i64>() - self.pages.frames_stated(page)
    }

    fn packets_fit(&self, page: usize) -> bool {
        let last_with_a_packet_after = self.pages.0[self.page_with_the_final_count].last_packet;
        let fits = |packet: usize| !(FIRST_PACKET_WITH_FRAMES..last_with_a_packet_after).contains(&packet) || i64::from(self.unplaced[packet].length_by_its_bits) == self.blocks.fitting(packet);
        self.pages.packets(page).all(fits) && !(page == self.page_with_the_final_count && self.refused_on_that_page.is_some())
    }

    fn is_odd_in_steps(&self, excess_frames: i64) -> bool {
        excess_frames != 0 && excess_frames.rem_euclid(2 * self.blocks.length_step()) == self.blocks.length_step()
    }

    fn a_size_is_misread(&self, doubtful: &DoubtfulPages) -> bool {
        doubtful.excess_frames != 0 && doubtful.excess_frames % self.blocks.length_step() == 0
    }

    fn doubtful_pages_from(&self, first: usize) -> DoubtfulPages {
        let mut doubtful = DoubtfulPages { pages: first..first, excess_frames: 0, fitting_frames: 0, packets_fit: true };
        while doubtful.pages.end < self.pages.0.len() {
            let page = doubtful.pages.end;
            let size_before_it_is_misread = page == self.page_with_the_final_count && self.is_odd_in_steps(doubtful.excess_frames);
            if self.excess_frames(page) == 0 && self.packets_fit(page) && !size_before_it_is_misread {
                break;
            }
            doubtful.excess_frames += self.excess_frames(page);
            doubtful.packets_fit &= self.packets_fit(page);
            if self.states_what_its_packets_add_up_to(page) {
                doubtful.fitting_frames += self.pages.packets(page).map(|packet| self.blocks.fitting(packet)).sum::<i64>();
            }
            doubtful.pages.end += 1;
        }
        doubtful
    }

    fn packets_of(&self, doubtful: &DoubtfulPages) -> Range<usize> {
        self.pages.packets(doubtful.pages.start).start..self.pages.packets(doubtful.pages.end - 1).end
    }

    fn plays_as_decoded(&self, doubtful: &DoubtfulPages) -> bool {
        doubtful.packets_fit && !self.a_size_is_misread(doubtful)
    }

    fn silent_frames(&self, doubtful: &DoubtfulPages, frames_before: u64) -> u64 {
        if doubtful.pages.end > self.page_with_the_final_count {
            let most_its_packets_hold = self.blocks.long as u64 * self.packets_of(doubtful).len() as u64;
            return self.pages.0[self.page_with_the_final_count].granule.saturating_sub(frames_before).min(most_its_packets_hold);
        }
        let misread = if self.a_size_is_misread(doubtful) { doubtful.excess_frames } else { 0 };
        (doubtful.fitting_frames - misread).max(0) as u64
    }
}

fn place(check: &PageCheck, data: &mut Vec<u8>) -> Result<Vec<Packet>, String> {
    let (unplaced, pages) = (check.unplaced, check.pages);
    let mut placed = Placed { packets: Vec::with_capacity(unplaced.len()), frames: 0, bytes_dropped: 0, long_block: check.blocks.long as u64 };
    let mut page = 0;
    while page < pages.0.len() {
        let doubtful = check.doubtful_pages_from(page);
        if doubtful.pages.is_empty() {
            placed.play(&unplaced[pages.packets(page)])?;
            page += 1;
            continue;
        }
        page = doubtful.pages.end;
        let packets = check.packets_of(&doubtful);
        if check.plays_as_decoded(&doubtful) {
            placed.play(&unplaced[packets])?;
            continue;
        }
        let silenced = packets.start.max(FIRST_PACKET_WITH_FRAMES)..packets.end;
        placed.play(&unplaced[packets.start..silenced.start])?;
        placed.silence(bytes_of(unplaced, silenced), check.silent_frames(&doubtful, placed.frames), data)?;
    }
    Ok(placed.packets)
}

struct Placed {
    packets: Vec<Packet>,
    frames: u64,
    bytes_dropped: usize,
    long_block: u64,
}

impl Placed {
    fn push(&mut self, bytes_end: usize, frames: u64) -> Result<(), String> {
        self.frames += frames;
        self.packets.push(Packet { bytes_end: bytes_end as u32, frames_end: u32::try_from(self.frames).map_err(|_| TOO_LONG)? });
        Ok(())
    }

    fn play(&mut self, these: &[Unplaced]) -> Result<(), String> {
        these.iter().try_for_each(|packet| self.push(packet.bytes_end as usize - self.bytes_dropped, packet.frames_added.into()))
    }

    fn silence(&mut self, bytes: Range<usize>, mut frames: u64, data: &mut Vec<u8>) -> Result<(), String> {
        let at = bytes.start - self.bytes_dropped;
        data.drain(at..bytes.end - self.bytes_dropped);
        self.bytes_dropped += bytes.len();
        loop {
            let in_one_packet = frames.min(self.long_block);
            self.push(at, in_one_packet)?;
            frames -= in_one_packet;
            if frames == 0 {
                return Ok(());
            }
        }
    }
}

/// A place in a `Track` and the decoder's state there. `read` gives the frames from that
/// place on. `lewton` takes memory for every packet, so a reader never runs on the
/// audio thread.
pub struct Reader {
    track: Arc<Track>,
    next_packet: usize,
    overlap: PreviousWindowRight,
    held: Vec<f32>,
    taken: usize,
    damage: Option<(usize, String)>,
}

impl Reader {
    /// A reader at the sound's first frame.
    pub fn new(track: Arc<Track>) -> Reader {
        Reader { track, next_packet: 0, overlap: PreviousWindowRight::new(), held: Vec::new(), taken: 0, damage: None }
    }

    pub fn track(&self) -> &Track {
        &self.track
    }

    /// Decodes the next frames into `out`, interleaved when stereo, and returns how many
    /// frames it wrote: as many as `out` holds, or fewer at the sound's end, where it
    /// returns 0 from then on.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        let kept = self.track.kept_channels;
        let mut done = 0;
        for out in out.chunks_exact_mut(kept) {
            while self.taken == self.held.len() {
                if self.next_packet == self.track.packets.len() {
                    return done;
                }
                self.decode_next();
            }
            out.copy_from_slice(&self.held[self.taken..self.taken + kept]);
            self.taken += kept;
            done += 1;
        }
        done
    }

    fn decode_next(&mut self) {
        let (bytes, frames) = self.track.packet(self.next_packet);
        let (channels, kept) = (self.track.ident.audio_channels as usize, self.track.kept_channels);
        self.held.clear();
        self.taken = 0;
        // `open` refuses a file with a packet of no bytes, in the decoder's words for it,
        // so only a silent stretch has none.
        let decoded = if bytes.is_empty() {
            Err(PAGE_DOES_NOT_ADD_UP.to_string())
        } else {
            read_audio_packet_generic::<InterleavedSamples<f32>>(&self.track.ident, &self.track.setup, bytes, &mut self.overlap).map_err(|e| VorbisError::from(e).to_string())
        };
        match decoded {
            Ok(decoded) => {
                for frame in decoded.samples.chunks_exact(channels).take(frames.len()) {
                    self.held.extend_from_slice(&frame[..kept]);
                }
            }
            Err(why) => {
                self.damage.get_or_insert((frames.start, why));
                // The packet after this one has no half to be added to, so it is silent too.
                self.overlap = PreviousWindowRight::new();
            }
        }
        self.held.resize(frames.len() * kept, 0.0);
        self.next_packet += 1;
    }

    /// Goes to `frame`: the next `read` returns exactly what `decode` returns from that
    /// frame on. It decodes two packets, wherever the frame lies, and reads no page.
    ///
    /// The samples are the decoder's own because a Vorbis packet is decoded from its own
    /// bytes and the right half of the packet before it, and that half is made from that
    /// packet's bytes alone. So the packet before for its half, and then the packet with
    /// the frame, give what decoding from the start gives.
    pub fn restart_at(&mut self, frame: usize) {
        let holder = self.track.packets.partition_point(|packet| packet.frames_end as usize <= frame);
        self.overlap = PreviousWindowRight::new();
        self.held.clear();
        self.taken = 0;
        self.next_packet = holder;
        if holder < self.track.packets.len() {
            self.next_packet = holder - 1;
            self.decode_next();
            self.decode_next();
            self.taken = (frame - self.track.packet(holder).1.start) * self.track.kept_channels;
        }
    }

    /// The first silence since this reader was made: the frame it starts at, and the
    /// decoder's words for the packet that did not decode or `open`'s for the pages that
    /// do not add up. `None` for a file that is not damaged.
    pub fn damage(&self) -> Option<(usize, &str)> {
        self.damage.as_ref().map(|(frame, why)| (*frame, why.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/../../tests/assets/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn files() -> [(&'static str, Vec<u8>); 2] {
        ["chord.ogg", "sides.ogg"].map(|name| (name, asset(name)))
    }

    fn blocks() -> impl Iterator<Item = usize> {
        (0..=12).map(|power| 1usize << power)
    }

    fn read_to_the_end(reader: &mut Reader, block: usize) -> Vec<f32> {
        let channels = reader.track().channels();
        let (mut samples, mut buffer) = (Vec::new(), vec![0.0f32; block * channels]);
        loop {
            let read = reader.read(&mut buffer);
            samples.extend_from_slice(&buffer[..read * channels]);
            if read < block {
                assert_eq!(reader.read(&mut buffer), 0, "nothing comes after the end");
                return samples;
            }
        }
    }

    #[test]
    fn reader_in_blocks_matches_decode() {
        for (name, bytes) in files() {
            let (rate, channels, whole) = decode(&bytes).unwrap();
            let track = Arc::new(Track::open(&bytes).unwrap());
            assert_eq!((track.rate(), track.channels(), track.frames()), (rate, channels, whole.len() / channels), "{name}");
            for block in blocks() {
                let mut reader = Reader::new(track.clone());
                assert!(read_to_the_end(&mut reader, block) == whole, "{name} in blocks of {block}");
                assert!(reader.damage().is_none());
            }
        }
    }

    #[test]
    fn restart_at_matches_decode_from_that_frame() {
        for (name, bytes) in files() {
            let (_, channels, whole) = decode(&bytes).unwrap();
            let frames = whole.len() / channels;
            let mut reader = Reader::new(Arc::new(Track::open(&bytes).unwrap()));
            let mut few = vec![0.0f32; 48 * channels];
            for frame in (0..=frames).rev() {
                reader.restart_at(frame);
                let read = reader.read(&mut few);
                assert_eq!(read, (frames - frame).min(48), "{name} from {frame}");
                assert!(few[..read * channels] == whole[frame * channels..(frame + read) * channels], "{name} from {frame}");
            }
            for (round, block) in blocks().enumerate() {
                let frame = [0, 1, 255, 256, 2000, 4097, frames - 1][round % 7];
                reader.restart_at(frame);
                assert!(read_to_the_end(&mut reader, block) == whole[frame * channels..], "{name} from {frame} in blocks of {block}");
            }
        }
    }

    #[test]
    fn open_refuses_a_bad_file_in_the_words_decode_has_for_it() {
        let (chord, sides) = (asset("chord.ogg"), asset("sides.ogg"));
        let mut flipped = sides.clone();
        let middle = flipped.len() / 2;
        flipped[middle] ^= 0xff;
        let again = asset("chord_again.ogg");
        let second_page = 4 + again[4..].windows(4).position(|four| four == b"OggS").unwrap();
        // Its first packet no longer starts with the word "vorbis".
        let mut not_vorbis = again.clone();
        not_vorbis[29] = b'V';
        not_vorbis[22..26].fill(0);
        let checksum = page_checksum(&not_vorbis[..second_page]);
        not_vorbis[22..26].copy_from_slice(&checksum.to_le_bytes());
        let bad: [(&str, Vec<u8>); 9] = [
            ("cut in half", chord[..chord.len() / 2].to_vec()),
            ("cut near its end", sides[..sides.len() - 100].to_vec()),
            ("zeroes at its end", [&chord[..chord.len() - 100], &[0u8; 100][..]].concat()),
            ("one damaged page", flipped),
            ("chained", [&chord[..], &again[..]].concat()),
            ("chained to one page", [&chord[..], &again[..second_page]].concat()),
            ("chained to half a file", [&chord[..], &again[..again.len() / 2]].concat()),
            ("chained to what is not Vorbis", [&chord[..], &not_vorbis[..]].concat()),
            ("a WAV", asset("chord.wav")),
        ];
        for (what, bytes) in bad {
            let (whole, streamed) = (decode(&bytes).unwrap_err(), Track::open(&bytes).err().unwrap());
            assert_eq!(streamed, whole, "{what}");
        }
    }

    #[test]
    fn a_packet_that_does_not_decode_is_silence_and_is_reported() {
        let bytes = asset("sides.ogg");
        let (_, channels, whole) = decode(&bytes).unwrap();
        let mut track = Track::open(&bytes).unwrap();
        // Damage in the packets as held, past any page checksum: the middle packet is
        // made a header packet, which no decoder takes for sound.
        let middle = track.packets.len() / 2;
        let (first_byte, spoiled) = (track.packets[middle - 1].bytes_end as usize, track.packet(middle).1);
        track.packet_bytes[first_byte] |= 1;
        let mut reader = Reader::new(Arc::new(track));
        let heard = read_to_the_end(&mut reader, 512);
        assert_eq!(heard.len(), whole.len());
        let (frame, why) = reader.damage().unwrap();
        assert_eq!((frame, why), (spoiled.start, "Vorbis bitstream audio decode problem"));
        assert!(heard[..spoiled.start * channels] == whole[..spoiled.start * channels]);
        assert!(heard[spoiled.start * channels..spoiled.end * channels].iter().all(|&s| s == 0.0));
        let after = reader.track().packet(middle + 1).1.end * channels;
        assert!(heard[spoiled.end * channels..after].iter().all(|&s| s == 0.0));
        assert!(heard[after..] == whole[after..] && heard[after..].iter().any(|&s| s != 0.0));
    }

    #[test]
    fn packets_past_the_end_are_not_kept() {
        let (chord, sides) = (asset("chord.ogg"), asset("sides.ogg"));
        let mut third_page = 0;
        for _ in 0..2 {
            third_page = page_end(&sides, third_page);
        }
        let longer = [&chord[..], &sides[third_page..]].concat();
        assert!(decode(&longer).is_err());
        let track = Arc::new(Track::open(&longer).unwrap());
        assert_eq!(track.bytes(), Track::open(&chord).unwrap().bytes());
        let mut reader = Reader::new(track);
        assert_eq!(read_to_the_end(&mut reader, 512), decode(&chord).unwrap().2);
        assert_eq!(reader.damage(), None);
    }

    /// The file with one bit changed and the checksum of the page that holds it set right,
    /// so only decoding the packet can find the damage.
    fn with_bit_flipped(file: &[u8], byte: usize, bit: u8) -> Vec<u8> {
        let mut page = 0;
        while page_end(file, page) <= byte {
            page = page_end(file, page);
        }
        let end = page_end(file, page);
        let mut damaged = file.to_vec();
        damaged[byte] ^= 1 << bit;
        damaged[page + 22..page + 26].fill(0);
        let checksum = page_checksum(&damaged[page..end]);
        damaged[page + 22..page + 26].copy_from_slice(&checksum.to_le_bytes());
        damaged
    }

    fn packet_starts(file: &[u8]) -> Vec<usize> {
        let (mut starts, mut page, mut fresh) = (Vec::new(), 0, true);
        while page < file.len() {
            let segments = file[page + 26] as usize;
            let mut at = page + 27 + segments;
            for &length in &file[page + 27..][..segments] {
                if fresh {
                    starts.push(at);
                }
                at += length as usize;
                fresh = length < 255;
            }
            page = at;
        }
        starts
    }

    const HEADER_PACKETS: usize = 3;

    /// The bits of an audio packet's first byte in a file with two modes, which is what
    /// an encoder writes: after the bit that marks it as audio come its mode, which is
    /// its block size, and a long block's flags for the sizes of the blocks beside it.
    const BLOCK_SIZE_BIT: u8 = 1;
    const NEXT_BLOCK_SIZE_BIT: u8 = 3;
    const LENGTH_BITS: std::ops::RangeInclusive<u8> = BLOCK_SIZE_BIT..=NEXT_BLOCK_SIZE_BIT;

    fn audio_packets_by_page(file: &[u8]) -> Vec<Range<usize>> {
        let (mut by_page, mut page, mut ended) = (Vec::new(), 0, 0);
        while page < file.len() {
            let before = ended;
            ended += file[page + 27..][..file[page + 26] as usize].iter().filter(|&&length| length < 255).count();
            if ended > before.max(HEADER_PACKETS) {
                by_page.push(before.max(HEADER_PACKETS) - HEADER_PACKETS..ended - HEADER_PACKETS);
            }
            page = page_end(file, page);
        }
        by_page
    }

    struct Clean {
        file: Vec<u8>,
        channels: usize,
        whole: Vec<f32>,
        track: Track,
        pages: Vec<Range<usize>>,
    }

    #[derive(Debug, PartialEq)]
    enum Played {
        RefusedAsDecodeRefusesIt,
        SilentInItsPagesAndTheRestInPlace,
        AsDecodePlaysIt { in_place: bool },
    }

    impl Clean {
        fn new(name: &str) -> Clean {
            let file = asset(name);
            let (_, channels, whole) = decode(&file).unwrap();
            Clean { channels, whole, track: Track::open(&file).unwrap(), pages: audio_packets_by_page(&file), file }
        }

        fn damaged(&self, packets: &[usize], bit: u8) -> Vec<u8> {
            let starts = packet_starts(&self.file);
            packets.iter().fold(self.file.clone(), |file, &packet| with_bit_flipped(&file, starts[HEADER_PACKETS + packet], bit))
        }

        fn frames_that_may_be_silent(&self, damaged: &[usize]) -> Range<usize> {
            let last_page = self.pages.len() - 1;
            let page_of = |packet: usize| self.pages.iter().position(|page| page.contains(&packet)).unwrap();
            let is_first_of_its_page = |packet: usize| packet == self.pages[page_of(packet)].start;
            let is_last_of_its_page = |packet: usize| packet + 1 == self.pages[page_of(packet)].end;
            let is_first_of_the_sound_with_the_last_page_next = |packet: usize| packet == 0 && last_page == 1;
            let first_silent_page = |&packet: &usize| page_of(packet).saturating_sub(usize::from(is_first_of_its_page(packet)));
            let last_silent_page = |&packet: &usize| (page_of(packet) + usize::from(is_last_of_its_page(packet) || is_first_of_the_sound_with_the_last_page_next(packet))).min(last_page);
            let (first, last) = (damaged.iter().map(first_silent_page).min().unwrap(), damaged.iter().map(last_silent_page).max().unwrap());
            let packet_after = self.pages[last].end.min(self.track.packets.len() - 1);
            self.track.packet(self.pages[first].start).1.start..self.track.packet(packet_after).1.end
        }

        #[track_caller]
        fn play_damaged(&self, packets: &[usize], bit: u8) -> Played {
            let what = format!("packets {packets:?}, bit {bit}");
            let (damaged, channels, whole) = (self.damaged(packets, bit), self.channels, &self.whole);
            let Ok(track) = Track::open(&damaged) else {
                assert!(decode(&damaged).is_err(), "{what}: `open` refuses what `decode` takes");
                return Played::RefusedAsDecodeRefusesIt;
            };
            let mut reader = Reader::new(Arc::new(track));
            let heard = read_to_the_end(&mut reader, 512);
            let stretch = self.frames_that_may_be_silent(packets);
            let inside = stretch.start * channels..stretch.end * channels;
            let in_place = heard.len() == whole.len() && heard[..inside.start] == whole[..inside.start] && heard[inside.end..] == whole[inside.end..];
            let clean_or_silent = |(heard, clean): (&[f32], &[f32])| heard == clean || heard.iter().all(|&s| s == 0.0);
            if in_place && heard[inside.clone()].chunks(channels).zip(whole[inside.clone()].chunks(channels)).all(clean_or_silent) {
                if heard != *whole {
                    let (silent_from, _) = reader.damage().unwrap_or_else(|| panic!("{what}: silence that is not reported"));
                    assert!(stretch.contains(&silent_from), "{what}: reported at frame {silent_from}, outside {stretch:?}");
                }
                reader.restart_at(stretch.end);
                assert!(read_to_the_end(&mut reader, 300) == whole[inside.end..], "{what}: from frame {}", stretch.end);
                return Played::SilentInItsPagesAndTheRestInPlace;
            }
            let decoded = decode(&damaged).map(|(_, _, decoded)| decoded);
            let moved = (0..whole.len().min(heard.len())).find(|at| !inside.contains(at) && heard[*at] != whole[*at]).map(|at| at / channels);
            assert!(decoded.as_ref() == Ok(&heard), "{what}: {} of {} frames, the first out of place outside {stretch:?} is {moved:?}, and `decode` plays something else", heard.len() / channels, whole.len() / channels);
            Played::AsDecodePlaysIt { in_place }
        }
    }

    const BOMB: &str = "../../assets/hourglass/sfx/bomb.ogg";
    const THUNDER: &str = "../../assets/hourglass/sfx/thunder.ogg";
    const WHOOSH: &str = "../../assets/hourglass/sfx/whoosh_reverse.ogg";
    const SHAFT: &str = "../../assets/hourglass/music/shaft.ogg";

    #[test]
    fn a_damaged_length_is_silence_and_the_rest_stays_in_place() {
        let worst: [(&str, &[usize], u8); 9] = [
            (WHOOSH, &[37], BLOCK_SIZE_BIT),
            (WHOOSH, &[63], BLOCK_SIZE_BIT),
            (WHOOSH, &[81], BLOCK_SIZE_BIT),
            (WHOOSH, &[104], NEXT_BLOCK_SIZE_BIT),
            (THUNDER, &[1], BLOCK_SIZE_BIT),
            (SHAFT, &[730], BLOCK_SIZE_BIT),
            (SHAFT, &[800], BLOCK_SIZE_BIT),
            (SHAFT, &[70, 71], BLOCK_SIZE_BIT),
            (SHAFT, &[730, 733], BLOCK_SIZE_BIT),
        ];
        for (name, packets, bit) in worst {
            let clean = Clean::new(name);
            assert!(decode(&clean.damaged(packets, bit)).is_err(), "{name} {packets:?}: `decode` refuses it");
            assert_eq!(clean.play_damaged(packets, bit), Played::SilentInItsPagesAndTheRestInPlace, "{name} {packets:?}");
        }
    }

    #[test]
    fn every_damaged_length_is_silence_in_place_or_plays_as_decode_plays_it() {
        let files: [(&str, &[(usize, u8)]); 5] =
            [("chord.ogg", &[]), ("sides.ogg", &[]), (BOMB, &[]), (THUNDER, &[]), (WHOOSH, &[(62, BLOCK_SIZE_BIT), (82, BLOCK_SIZE_BIT), (91, BLOCK_SIZE_BIT)])];
        for (name, out_of_place_as_decode_plays_them) in files {
            let clean = Clean::new(name);
            let (mut silent, mut found) = (0, Vec::new());
            for packet in 0..clean.pages.last().unwrap().end {
                for bit in LENGTH_BITS {
                    match clean.play_damaged(&[packet], bit) {
                        Played::SilentInItsPagesAndTheRestInPlace => silent += 1,
                        Played::AsDecodePlaysIt { in_place: false } => found.push((packet, bit)),
                        Played::AsDecodePlaysIt { in_place: true } | Played::RefusedAsDecodeRefusesIt => {}
                    }
                }
            }
            assert_eq!(found, out_of_place_as_decode_plays_them, "{name}");
            assert!(silent > 30, "{name}: {silent} files");
        }
    }

    #[test]
    fn two_damaged_lengths_on_a_page_are_silence_in_place() {
        for name in [BOMB, WHOOSH] {
            let clean = Clean::new(name);
            let mut silent = 0;
            for page in &clean.pages {
                for first in page.clone() {
                    for second in (first + 1..page.end).take(8) {
                        match clean.play_damaged(&[first, second], BLOCK_SIZE_BIT) {
                            Played::SilentInItsPagesAndTheRestInPlace => silent += 1,
                            Played::RefusedAsDecodeRefusesIt => {}
                            played => panic!("{name}, packets {first} and {second}: {played:?}"),
                        }
                    }
                }
            }
            assert!(silent > 300, "{name}: {silent} files");
        }
    }

    fn page_end(file: &[u8], page: usize) -> usize {
        let segments = file[page + 26] as usize;
        page + 27 + segments + file[page + 27..][..segments].iter().map(|&length| length as usize).sum::<usize>()
    }

    fn page_checksum(page: &[u8]) -> u32 {
        page.iter().fold(0u32, |sum, &byte| (0..8).fold(sum ^ (byte as u32) << 24, |sum, _| if sum >> 31 == 1 { sum << 1 ^ 0x04c1_1db7 } else { sum << 1 }))
    }

    /// A page in the middle of a file that states a count of all ones, which in Ogg
    /// means that no packet ends on it, with its checksum right. The file is read, and
    /// is as long as it was: only the last page's count sets a sound's length.
    #[test]
    fn a_page_count_of_all_ones_is_read() {
        let mut bytes = asset("../../assets/hourglass/sfx/bomb.ogg");
        let frames = Track::open(&bytes).unwrap().frames();
        let mut page = 0;
        for _ in 0..2 {
            page = page_end(&bytes, page);
        }
        let end = page_end(&bytes, page);
        assert!(&bytes[page..page + 4] == b"OggS" && end < bytes.len(), "a whole page, and not the last");
        bytes[page + 6..page + 14].fill(0xff);
        bytes[page + 22..page + 26].fill(0);
        let checksum = page_checksum(&bytes[page..end]);
        bytes[page + 22..page + 26].copy_from_slice(&checksum.to_le_bytes());

        let track = Arc::new(Track::open(&bytes).unwrap());
        assert_eq!(track.frames(), frames);
        let mut reader = Reader::new(track);
        assert_eq!(read_to_the_end(&mut reader, 1024).len(), frames * reader.track().channels());
        assert!(reader.damage().is_none());
    }
}
