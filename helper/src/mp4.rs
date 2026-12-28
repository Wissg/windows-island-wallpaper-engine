//! Starting a video somewhere else than at its beginning.
//!
//! Wallpaper Engine always plays a video from the start and has no command to
//! move in it. So it gets a copy that begins at the wanted moment, goes on to
//! the end and then to what came before: it loops like the original. Nothing is
//! encoded again and the original is only read.
//!
//! The data is in the new order too: Windows' player stays black when the index
//! alone jumps back by a lot. The index comes first and the sound is next to its
//! pictures, so that it can play while the rest is still being copied. In some
//! originals they are hundreds of megabytes apart.
//!
//! A video can only be decoded from a keyframe on. The frames between the last
//! keyframe and the wanted moment come first, squeezed into almost no time.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// More than any real index: a damaged file must not fill the memory.
const LARGEST_INDEX: u64 = 256 << 20;
/// The time scale is raised to at least this, so that a tick is very short.
const FINE: u32 = 90_000;
/// Samples that follow each other in the file, in one chunk.
const CHUNK: u32 = 30;
/// Large reads: an SSD can be slow with data that was written long ago.
const BUFFER: usize = 4 << 20;
/// There is little sound, and it can be between pictures that aren't needed.
const SOUND_BUFFER: usize = 64 << 10;
pub const STEP: u64 = 2 << 20;
/// The sound is this many seconds ahead of its pictures in the data.
const MARGIN: f64 = 0.25;
/// Seconds of the video that are there before it plays.
const AHEAD: f64 = 1.5;

pub struct Movie {
    moov: Vec<u8>,
    /// The box that says what kind of file it is.
    kind: Vec<u8>,
    scale: u32,
    video: Track,
    audio: Option<Track>,
}

struct Track {
    /// Position of its `trak` in the index.
    trak: (usize, usize),
    scale: u32,
    /// The movie's scale.
    movie: f64,
    samples: Vec<Sample>,
    /// Every sample can be decoded by itself.
    all_sync: bool,
}

#[derive(Clone, Copy)]
struct Sample {
    at: u64,
    size: u32,
    /// Which sample description it uses.
    kind: u32,
    /// When it is shown, in the track's scale; the movie starts at 0.
    pts: i64,
    lasts: u32,
    sync: bool,
}

/// A sample of the new order, with its new time.
struct Placed {
    sample: Sample,
    pts: i64,
    /// Where its data goes, from the start of the data.
    to: u64,
}

/// A copy that starts elsewhere.
pub struct Start {
    /// Everything before the data.
    head: Vec<u8>,
    /// Where the data comes from, in the order of the copy.
    pieces: Vec<Piece>,
    /// How much data there is.
    len: u64,
    /// Where each picture and sound ends in the data, and the second when it
    /// has to be there.
    needs: Vec<(u64, f64)>,
    /// Bytes that it plays per second.
    pub pace: u64,
}

struct Piece {
    from: u64,
    size: u32,
    sound: bool,
}

/// Writes a copy bit by bit.
pub struct Copier<'a> {
    start: &'a Start,
    /// How many pieces are there.
    pub done: usize,
    /// One for the pictures and one for the sound: both are read in order.
    from: [BufReader<File>; 2],
    /// Where those are.
    at: [u64; 2],
    to: File,
    buffer: Vec<u8>,
}

impl<'a> Copier<'a> {
    /// `done`: how many pieces are there already.
    pub fn new(start: &'a Start, from: &Path, to: File, done: usize) -> io::Result<Self> {
        let open = |size| io::Result::Ok(BufReader::with_capacity(size, File::open(from)?));
        let mut copier = Self {
            start,
            done,
            from: [open(BUFFER)?, open(SOUND_BUFFER)?],
            at: [0; 2],
            to,
            buffer: Vec::with_capacity(BUFFER * 2),
        };
        let before = start.pieces.iter().take(done).map(|p| u64::from(p.size));
        let at = start.head.len() as u64 + before.sum::<u64>();
        copier.to.seek(SeekFrom::Start(at))?;
        Ok(copier)
    }

    pub fn is_done(&self) -> bool {
        self.done >= self.start.pieces.len()
    }

    /// Copies about `most` bytes; returns how many.
    pub fn copy(&mut self, most: u64) -> io::Result<u64> {
        let mut copied = 0;
        while copied < most && !self.is_done() {
            let piece = &self.start.pieces[self.done];
            let i = usize::from(piece.sound);
            // Keeps what it has read when that is close.
            self.from[i].seek_relative(piece.from as i64 - self.at[i] as i64)?;
            let old = self.buffer.len();
            self.buffer.resize(old + piece.size as usize, 0);
            self.from[i].read_exact(&mut self.buffer[old..])?;
            self.at[i] = piece.from + u64::from(piece.size);
            self.done += 1;
            copied += u64::from(piece.size);
            if self.buffer.len() >= BUFFER {
                self.to.write_all(&self.buffer)?;
                self.buffer.clear();
            }
        }
        self.to.write_all(&self.buffer)?;
        self.buffer.clear();
        Ok(copied)
    }
}

// Reading

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// The boxes between two positions: name, start of the content, end.
fn boxes(b: &[u8], mut at: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    while at + 8 <= end {
        let (Some(size), Some(name)) = (be32(b, at), b.get(at + 4..at + 8)) else {
            break;
        };
        let (size, head) = match size {
            0 => (end - at, 8),
            1 => (be64(b, at + 8).unwrap_or(0) as usize, 16),
            n => (n as usize, 8),
        };
        if size < head || size > end - at {
            break;
        }
        out.push((name.try_into().unwrap(), at + head, at + size));
        at += size;
    }
    out
}

fn find(b: &[u8], within: (usize, usize), path: &[&[u8; 4]]) -> Option<(usize, usize)> {
    path.iter().try_fold(within, |(start, end), name| {
        let mut all = boxes(b, start, end).into_iter();
        all.find(|(n, ..)| n == *name).map(|(_, s, e)| (s, e))
    })
}

/// Time scale of a `mvhd` or `mdhd`.
fn scale_of(b: &[u8], at: usize) -> Option<u32> {
    let long = *b.get(at)? != 0;
    be32(b, at + if long { 20 } else { 12 }).filter(|s| *s > 0)
}

impl Movie {
    /// `None` for anything this can't handle for sure.
    pub fn read(path: &Path) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let (mut at, mut index, mut kind) = (0u64, None, Vec::new());
        while at + 8 <= len {
            let mut head = [0; 16];
            file.seek(SeekFrom::Start(at)).ok()?;
            let got = file.read(&mut head).ok()?;
            let size = match be32(&head, 0)? {
                // Until the end of the file: nothing could come after it.
                0 => return None,
                1 if got == 16 => be64(&head, 8)?,
                n => n.into(),
            };
            if size < 8 || size > len - at || &head[4..8] == b"moof" {
                return None;
            }
            if &head[4..8] == b"moov" {
                if index.is_some() || be32(&head, 0)? == 1 || size > LARGEST_INDEX {
                    return None;
                }
                let mut moov = vec![0; size as usize];
                file.seek(SeekFrom::Start(at)).ok()?;
                file.read_exact(&mut moov).ok()?;
                index = Some(moov);
            }
            if &head[4..8] == b"ftyp" && size < 4096 {
                kind = vec![0; size as usize];
                file.seek(SeekFrom::Start(at)).ok()?;
                file.read_exact(&mut kind).ok()?;
            }
            at += size;
        }
        Self::parse(index?, kind, len)
    }

    fn parse(moov: Vec<u8>, kind: Vec<u8>, len: u64) -> Option<Self> {
        let all = (8, moov.len());
        if find(&moov, all, &[b"mvex"]).is_some() {
            return None;
        }
        let scale = scale_of(&moov, find(&moov, all, &[b"mvhd"])?.0)?;
        let (mut video, mut audio) = (None, None);
        for (name, start, end) in boxes(&moov, all.0, all.1) {
            if &name != b"trak" {
                continue;
            }
            let trak = (start, end);
            let Some(minf) = find(&moov, trak, &[b"mdia", b"minf"]) else {
                continue;
            };
            let has = |name| find(&moov, minf, &[name]).is_some();
            if has(b"vmhd") && video.is_none() {
                video = Some(Track::parse(&moov, trak, scale, len)?);
            } else if has(b"smhd") && audio.is_none() {
                audio = Some(Track::parse(&moov, trak, scale, len)?);
            }
        }
        let video: Track = video?;
        if video.samples.len() < 2 || !video.samples[0].sync {
            return None;
        }
        Some(Self {
            moov,
            kind,
            scale,
            video,
            audio: audio.filter(|a: &Track| a.all_sync && !a.samples.is_empty()),
        })
    }

    /// In milliseconds.
    pub fn duration(&self) -> u64 {
        let (start, end) = self.video.span();
        let ms = i128::from(end - start) * 1000 / i128::from(self.video.scale);
        ms as u64
    }

    /// The copy that starts at `ms`.
    pub fn start_at(&self, ms: u64) -> Start {
        let ms = ms.min(self.duration());
        let fine = FINE.div_ceil(self.video.scale);
        let (mut video, seconds) = self.video.from(ms, fine);
        let scale = self.video.scale * fine;
        let start = self.video.span().0 as f64 / f64::from(self.video.scale);
        let mut audio = self
            .audio
            .as_ref()
            .map(|a| (a, a.turned(start + ms as f64 / 1000.0, seconds)));

        // Each sound goes before the picture that is shown just after it.
        let (mut pieces, mut needs, mut len) = (Vec::new(), Vec::new(), 0);
        let mut place = |p: &mut Placed, seconds: f64, sound| {
            p.to = len;
            len += u64::from(p.sample.size);
            needs.push((len, seconds));
            pieces.push(Piece {
                from: p.sample.at,
                size: p.sample.size,
                sound,
            });
        };
        let mut sounds = audio
            .iter_mut()
            .flat_map(|(a, (placed, wait))| {
                let (scale, wait) = (f64::from(a.scale), *wait);
                placed
                    .iter_mut()
                    .map(move |p| (p.pts as f64 / scale + wait, p))
            })
            .peekable();
        for p in &mut video {
            let seconds = p.pts as f64 / f64::from(scale);
            while let Some((at, sound)) = sounds.next_if(|(at, _)| *at <= seconds + MARGIN) {
                place(sound, at, true);
            }
            place(p, seconds, false);
        }
        for (at, sound) in sounds {
            place(sound, at, true);
        }

        let end = (seconds * f64::from(self.scale)).round() as u64;
        let index = |base| {
            let mut content = Vec::new();
            if let Some((start, stop)) = find(&self.moov, (8, self.moov.len()), &[b"mvhd"]) {
                let mut mvhd = self.moov[start..stop].to_vec();
                set_time(&mut mvhd, None, end);
                put(&mut content, b"mvhd", &mvhd);
            }
            let trak = self.video.write(&self.moov, &video, base, scale, end, 0);
            put(&mut content, b"trak", &trak);
            if let Some((audio, (placed, wait))) = &audio {
                let wait = (wait * f64::from(self.scale)) as u64;
                let trak = audio.write(&self.moov, placed, base, audio.scale, end, wait);
                put(&mut content, b"trak", &trak);
            }
            let mut moov = Vec::new();
            put(&mut moov, b"moov", &content);
            moov
        };
        // It says where the data is, which depends on its own size. That size
        // is the same wherever the data is.
        let base = (self.kind.len() + index(0).len() + 16) as u64;
        let mut head = [&self.kind[..], &index(base)].concat();
        // A box with a long size.
        head.extend(1u32.to_be_bytes());
        head.extend(b"mdat");
        head.extend((len + 16).to_be_bytes());
        Start {
            pace: (len as f64 / seconds.max(0.001)) as u64,
            head,
            pieces,
            len,
            needs,
        }
    }
}

impl Start {
    /// The size of the whole copy.
    pub fn size(&self) -> u64 {
        self.head.len() as u64 + self.len
    }

    /// How much data has to be there before it plays, when the rest follows at
    /// `speed` bytes per second.
    pub fn first(&self, speed: f64) -> u64 {
        let need = |(end, seconds): &(u64, f64)| {
            end.saturating_sub(((seconds - AHEAD).max(0.0) * speed) as u64)
        };
        self.needs.iter().map(need).max().unwrap_or(0)
    }

    /// Writes as much as it needs to play while the rest follows. The file has
    /// its full size right away; returns how many pieces are there and the file,
    /// or `None` when it isn't ready after `patience`.
    pub fn write(
        &self,
        from: &Path,
        to: &Path,
        patience: Duration,
    ) -> io::Result<Option<(usize, File)>> {
        let mut to = File::create(to)?;
        to.set_len(self.size())?;
        to.write_all(&self.head)?;
        let mut copier = Copier::new(self, from, to, 0)?;
        let (begin, mut done) = (Instant::now(), 0);
        while !copier.is_done() {
            done += copier.copy(STEP)?;
            let taken = begin.elapsed();
            // It may get slower.
            let speed = done as f64 / taken.as_secs_f64().max(0.001) * 0.7;
            if done >= self.first(speed) {
                break;
            }
            if taken > patience {
                return Ok(None);
            }
        }
        Ok(Some((copier.done, copier.to)))
    }

    pub fn is_whole(&self, done: usize) -> bool {
        done >= self.pieces.len()
    }
}

impl Track {
    fn parse(b: &[u8], trak: (usize, usize), movie_scale: u32, len: u64) -> Option<Self> {
        let scale = scale_of(b, find(b, trak, &[b"mdia", b"mdhd"])?.0)?;
        let stbl = find(b, trak, &[b"mdia", b"minf", b"stbl"])?;
        let table = |name| find(b, stbl, &[name]).map(|(s, _)| s);
        let shift = edits(b, trak, scale, movie_scale)?;

        let sizes = table(b"stsz")?;
        let (same, count) = (be32(b, sizes + 4)?, be32(b, sizes + 8)? as usize);
        if same == 0 && count > b.len() {
            return None;
        }
        let syncs = table(b"stss");
        let mut samples = Vec::with_capacity(count.min(1 << 20));
        let mut lasting = runs(b, table(b"stts")?)?;
        let mut later: Box<dyn Iterator<Item = u32>> = match table(b"ctts") {
            Some(at) => Box::new(runs(b, at)?),
            None => Box::new(std::iter::repeat(0)),
        };
        let (offsets, long) = match table(b"stco") {
            Some(at) => (at, false),
            None => (table(b"co64")?, true),
        };
        let chunks = be32(b, offsets + 4)? as usize;
        let map = table(b"stsc")?;
        let entries = be32(b, map + 4)? as usize;
        let field = |entry: usize, i: usize| be32(b, map + 8 + entry * 12 + i * 4);
        let (mut entry, mut dts) = (0, 0i64);
        for chunk in 0..chunks {
            while entry + 1 < entries && field(entry + 1, 0)? as usize <= chunk + 1 {
                entry += 1;
            }
            let (per, kind) = (field(entry, 1)?, field(entry, 2)?);
            let mut at = match long {
                true => be64(b, offsets + 8 + chunk * 8)?,
                false => be32(b, offsets + 8 + chunk * 4)?.into(),
            };
            for _ in 0..per {
                let i = samples.len();
                if i == count {
                    break;
                }
                let size = match same {
                    0 => be32(b, sizes + 12 + i * 4)?,
                    n => n,
                };
                let end = at.checked_add(size.into()).filter(|end| *end <= len)?;
                let lasts = lasting.next()?;
                samples.push(Sample {
                    at,
                    size,
                    kind,
                    pts: dts + i64::from(later.next()? as i32) + shift,
                    lasts,
                    sync: syncs.is_none(),
                });
                at = end;
                dts += i64::from(lasts);
            }
        }
        if samples.len() != count {
            return None;
        }
        if let Some(at) = syncs {
            for i in 0..be32(b, at + 4)? as usize {
                let sample = be32(b, at + 8 + i * 4)?.checked_sub(1)?;
                samples.get_mut(sample as usize)?.sync = true;
            }
        }
        Some(Self {
            trak,
            scale,
            movie: f64::from(movie_scale),
            all_sync: samples.iter().all(|s| s.sync),
            samples,
        })
    }

    /// When its first sample is shown, and when its last one ends.
    fn span(&self) -> (i64, i64) {
        let start = self.samples.iter().map(|s| s.pts).min().unwrap_or(0);
        let last = self.samples.iter().map(|s| s.pts).max().unwrap_or(0);
        // The durations follow the decoding order: only their sum counts.
        let all: i64 = self.samples.iter().map(|s| i64::from(s.lasts)).sum();
        (start, (start + all).max(last + 1))
    }

    /// The video from `ms` on, then from its start until there; also how long
    /// that lasts, in seconds. Times are multiplied by `fine`.
    fn from(&self, ms: u64, fine: u32) -> (Vec<Placed>, f64) {
        let all = &self.samples;
        let (start, end) = self.span();
        let fine = i64::from(fine);
        let wanted = start + (i128::from(ms) * i128::from(self.scale) / 1000) as i64;
        // The last picture stays reachable.
        let last = all.iter().map(|s| s.pts).max().unwrap_or(start);
        let wanted = wanted.min(last);
        let key = all.iter().rposition(|s| s.sync && s.pts <= wanted);
        let key = key.unwrap_or(0);
        let sorted = |samples: &[Sample], keep: &dyn Fn(i64) -> bool| {
            let mut out: Vec<i64> = samples.iter().map(|s| s.pts).collect();
            out.retain(|pts| keep(*pts));
            out.sort_unstable();
            out
        };
        let rank = |sorted: &[i64], pts| sorted.partition_point(|p| *p < pts) as i64;

        // Those before the wanted moment: a tick each, in the order they show.
        let early = sorted(&all[key..], &|pts| pts < wanted);
        let lead = early.len() as i64;
        let first = all[key..].iter().map(|sample| Placed {
            sample: *sample,
            pts: match sample.pts < wanted {
                true => rank(&early, sample.pts),
                false => lead + (sample.pts - wanted) * fine,
            },
            to: 0,
        });

        // Then what came before. Pictures that others need but that belong
        // after the wanted moment end up in the last ticks.
        let until = all.iter().rposition(|s| s.pts < wanted);
        let rest = &all[..until.map_or(0, |i| i + 1)];
        let turn = lead + (end - wanted) * fine;
        let total = turn + (wanted - start) * fine;
        let spare = sorted(rest, &|pts| pts >= wanted);
        let then = rest.iter().map(|sample| Placed {
            sample: *sample,
            pts: match sample.pts < wanted {
                true => turn + (sample.pts - start) * fine,
                false => total + rank(&spare, sample.pts),
            },
            to: 0,
        });
        let total = total + spare.len() as i64;
        let seconds = total as f64 / (f64::from(self.scale) * fine as f64);
        (first.chain(then).collect(), seconds)
    }

    /// The sound that goes with it, and how long it waits before it starts.
    /// Both in seconds: the wanted moment, how long the video lasts.
    fn turned(&self, from: f64, seconds: f64) -> (Vec<Placed>, f64) {
        let units = |s: f64| (s * f64::from(self.scale)) as i64;
        let (wanted, total) = (units(from), units(seconds));
        let fits: Vec<&Sample> = self.samples.iter().filter(|s| s.pts < total).collect();
        let first = fits.partition_point(|s| s.pts < wanted);
        let place = |samples: &[&Sample], by: i64| {
            let place = |s: &&Sample| Placed {
                sample: **s,
                pts: s.pts + by,
                to: 0,
            };
            samples.iter().map(place).collect::<Vec<_>>()
        };
        let mut placed = place(&fits[first..], -wanted);
        placed.extend(place(&fits[..first], total - wanted));
        let wait = placed.first().map_or(0, |p| p.pts);
        for p in &mut placed {
            p.pts -= wait;
        }
        // Up to one sound sample is only rounding.
        let wait = wait as f64 / f64::from(self.scale);
        (placed, if wait > 0.1 { wait } else { 0.0 })
    }

    // Writing

    /// The content of its new `trak`. `end` and `wait` are in the movie's scale.
    fn write(
        &self,
        b: &[u8],
        placed: &[Placed],
        base: u64,
        scale: u32,
        end: u64,
        wait: u64,
    ) -> Vec<u8> {
        let total =
            (end.saturating_sub(wait) as f64 / self.movie * f64::from(scale)).round() as i64;
        // Decoding times: the display times in order, as early as they have to
        // be for every picture to be decoded before it is shown.
        let mut times: Vec<i64> = placed.iter().map(|p| p.pts).collect();
        times.sort_unstable();
        for i in 1..times.len() {
            times[i] = times[i].max(times[i - 1] + 1);
        }
        let early = placed.iter().zip(&times).map(|(p, t)| t - p.pts);
        let early = early.max().unwrap_or(0).max(0);

        let (mut stts, mut ctts, mut stss) = (Runs::default(), Runs::default(), Vec::new());
        let (mut sizes, mut offsets) = (Vec::new(), Vec::<u64>::new());
        // Per chunk: its number of samples and their description.
        let mut chunks: Vec<[u32; 2]> = Vec::new();
        let mut next = 0;
        for (i, p) in placed.iter().enumerate() {
            let at = base + p.to;
            stts.push(match times.get(i + 1) {
                Some(t) => (t - times[i]) as u32,
                None => (total - times[i]).clamp(1, i64::from(u32::MAX)) as u32,
            });
            ctts.push((p.pts - times[i] + early) as u32);
            if p.sample.sync {
                stss.push(i as u32 + 1);
            }
            sizes.push(p.sample.size);
            match chunks.last_mut() {
                Some([count, kind]) if at == next && *kind == p.sample.kind && *count < CHUNK => {
                    *count += 1;
                }
                _ => {
                    offsets.push(at);
                    chunks.push([1, p.sample.kind]);
                }
            }
            next = at + u64::from(p.sample.size);
        }
        let mut stsc: Vec<[u32; 3]> = Vec::new();
        for (i, [count, kind]) in chunks.iter().enumerate() {
            if stsc.last().is_none_or(|l| l[1..] != [*count, *kind]) {
                stsc.push([i as u32 + 1, *count, *kind]);
            }
        }
        let lasts = times.last().map_or(0, |t| *t as u64) + u64::from(stts.last);

        let within =
            |path: &[&[u8; 4]]| find(b, self.trak, path).map_or(&b[..0], |(s, e)| &b[s..e]);
        let mut stbl = Vec::new();
        put(
            &mut stbl,
            b"stsd",
            within(&[b"mdia", b"minf", b"stbl", b"stsd"]),
        );
        put(
            &mut stbl,
            b"stts",
            &table(stts.runs.len(), &stts.runs.concat()),
        );
        if early > 0 {
            put(
                &mut stbl,
                b"ctts",
                &table(ctts.runs.len(), &ctts.runs.concat()),
            );
        }
        if !self.all_sync {
            put(&mut stbl, b"stss", &table(stss.len(), &stss));
        }
        put(&mut stbl, b"stsc", &table(stsc.len(), &stsc.concat()));
        let stsz = [&[0; 8], &table(sizes.len(), &sizes)[4..]].concat();
        put(&mut stbl, b"stsz", &stsz);
        let halves = offsets.iter().flat_map(|o| [(o >> 32) as u32, *o as u32]);
        let halves: Vec<u32> = halves.collect();
        put(&mut stbl, b"co64", &table(offsets.len(), &halves));

        let mut minf = Vec::new();
        for name in [b"vmhd", b"smhd", b"dinf"] {
            let content = within(&[b"mdia", b"minf", name]);
            if !content.is_empty() {
                put(&mut minf, name, content);
            }
        }
        put(&mut minf, b"stbl", &stbl);
        let mut mdia = Vec::new();
        let mut mdhd = within(&[b"mdia", b"mdhd"]).to_vec();
        set_time(&mut mdhd, Some(scale), lasts);
        put(&mut mdia, b"mdhd", &mdhd);
        put(&mut mdia, b"hdlr", within(&[b"mdia", b"hdlr"]));
        put(&mut mdia, b"minf", &minf);

        let mut tkhd = within(&[b"tkhd"]).to_vec();
        if tkhd.first() == Some(&0) {
            write32(&mut tkhd, 20, end as u32);
        } else {
            write32(&mut tkhd, 28, (end >> 32) as u32);
            write32(&mut tkhd, 32, end as u32);
        }
        let mut edits = Vec::new();
        if wait > 0 {
            edits.extend([wait as u32, u32::MAX, 0x1_0000]);
        }
        edits.extend([end.saturating_sub(wait) as u32, early as u32, 0x1_0000]);
        let (mut trak, mut edts) = (Vec::new(), Vec::new());
        put(&mut edts, b"elst", &table(edits.len() / 3, &edits));
        put(&mut trak, b"tkhd", &tkhd);
        put(&mut trak, b"edts", &edts);
        put(&mut trak, b"mdia", &mdia);
        trak
    }
}

/// What the edit list adds to the times: it can skip the start, or wait before
/// it. `None` when it does more than that.
fn edits(b: &[u8], trak: (usize, usize), scale: u32, movie_scale: u32) -> Option<i64> {
    let Some((at, _)) = find(b, trak, &[b"edts", b"elst"]) else {
        return Some(0);
    };
    let long = *b.get(at)? != 0;
    let (mut shift, mut started) = (0i64, false);
    for i in 0..be32(b, at + 4)? as usize {
        let (lasts, media) = if long {
            let e = at + 8 + i * 20;
            (be64(b, e)?, be64(b, e + 8)? as i64)
        } else {
            let e = at + 8 + i * 12;
            (be32(b, e)?.into(), i64::from(be32(b, e + 4)? as i32))
        };
        // Longer than a day is damage.
        if started || media < -1 || media > i64::from(u32::MAX) {
            return None;
        }
        if media == -1 {
            let wait = i128::from(lasts) * i128::from(scale) / i128::from(movie_scale);
            shift += i64::try_from(wait).ok().filter(|w| *w < 1 << 40)?;
        } else {
            shift -= media;
            started = true;
        }
    }
    Some(shift)
}

/// The values of an `stts` or `ctts`, one per sample.
fn runs(b: &[u8], at: usize) -> Option<impl Iterator<Item = u32> + '_> {
    let entries = be32(b, at + 4)? as usize;
    b.get(at + 8..at + 8 + entries.checked_mul(8)?)?;
    let entry = move |i| Some((be32(b, at + 8 + i * 8)?, be32(b, at + 12 + i * 8)?));
    let all = (0..entries).filter_map(entry);
    Some(all.flat_map(|(n, value)| std::iter::repeat_n(value, n as usize)))
}

/// Values and how often each comes in a row.
#[derive(Default)]
struct Runs {
    runs: Vec<[u32; 2]>,
    last: u32,
}

impl Runs {
    fn push(&mut self, value: u32) {
        match self.runs.last_mut() {
            Some([n, v]) if *v == value => *n += 1,
            _ => self.runs.push([1, value]),
        }
        self.last = value;
    }
}

/// Version and flags (0), a count, then the values.
fn table(count: usize, values: &[u32]) -> Vec<u8> {
    let head = [0, count as u32].into_iter();
    let all = head.chain(values.iter().copied());
    all.flat_map(u32::to_be_bytes).collect()
}

fn put(out: &mut Vec<u8>, name: &[u8; 4], content: &[u8]) {
    out.extend((content.len() as u32 + 8).to_be_bytes());
    out.extend(name);
    out.extend(content);
}

fn write32(b: &mut [u8], at: usize, value: u32) {
    if let Some(place) = b.get_mut(at..at + 4) {
        place.copy_from_slice(&value.to_be_bytes());
    }
}

/// Changes a `mvhd` or `mdhd`.
fn set_time(b: &mut [u8], scale: Option<u32>, lasts: u64) {
    let long = b.first() != Some(&0);
    if let Some(scale) = scale {
        write32(b, if long { 20 } else { 12 }, scale);
    }
    if long {
        write32(b, 24, (lasts >> 32) as u32);
        write32(b, 28, lasts as u32);
    } else {
        write32(b, 16, u32::try_from(lasts).unwrap_or(u32::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Tables = Vec<(&'static [u8; 4], Vec<u8>)>;

    fn trak(media: &[u8; 4], scale: u32, tables: Tables) -> Vec<u8> {
        let (mut stbl, mut minf, mut mdia, mut trak) = (vec![], vec![], vec![], vec![]);
        for (name, content) in tables {
            put(&mut stbl, name, &content);
        }
        put(&mut minf, media, &[0; 8]);
        put(&mut minf, b"stbl", &stbl);
        let mut mdhd = vec![0; 24];
        set_time(&mut mdhd, Some(scale), 0);
        put(&mut mdia, b"mdhd", &mdhd);
        put(&mut mdia, b"hdlr", &[0; 24]);
        put(&mut mdia, b"minf", &minf);
        put(&mut trak, b"tkhd", &[0; 84]);
        put(&mut trak, b"mdia", &mdia);
        trak
    }

    /// 8 pictures of 1 s, a keyframe every 4, shown in the order
    /// 0 2 1 3 4 6 5 7; and 16 sounds of 0.5 s.
    fn file() -> Vec<u8> {
        let stsz = |size: u32, n: u32| {
            table(0, &[])[..4]
                .iter()
                .copied()
                .chain(size.to_be_bytes())
                .chain(n.to_be_bytes())
                .collect::<Vec<u8>>()
        };
        let ctts = [1, 1, 1, 2, 1, 0, 1, 1];
        let ctts = [ctts, ctts].concat();
        let video = vec![
            (b"stsd", vec![0; 8]),
            (b"stts", table(1, &[8, 1])),
            (b"ctts", table(8, &ctts)),
            (b"stss", table(2, &[1, 5])),
            (b"stsc", table(1, &[1, 8, 1])),
            (b"stsz", stsz(10, 8)),
            (b"stco", table(1, &[16])),
        ];
        let audio = vec![
            (b"stsd", vec![0; 8]),
            (b"stts", table(1, &[16, 4])),
            (b"stsc", table(1, &[1, 16, 1])),
            (b"stsz", stsz(5, 16)),
            (b"stco", table(1, &[96])),
        ];
        let (mut out, mut moov) = (vec![], vec![]);
        put(&mut out, b"ftyp", &[]);
        let pictures = (0..8).flat_map(|i| [i; 10]);
        let sounds = (100..116).flat_map(|i| [i; 5]);
        let data: Vec<u8> = pictures.chain(sounds).collect();
        put(&mut out, b"mdat", &data);
        let mut mvhd = vec![0; 100];
        set_time(&mut mvhd, Some(1000), 8000);
        put(&mut moov, b"mvhd", &mvhd);
        put(&mut moov, b"trak", &trak(b"vmhd", 1, video));
        put(&mut moov, b"trak", &trak(b"smhd", 8, audio));
        put(&mut out, b"moov", &moov);
        out
    }

    /// What the samples hold, in the order they show, and when.
    fn shown(file: &Path, track: &Track) -> (Vec<u8>, Vec<f64>) {
        let bytes = std::fs::read(file).unwrap();
        let mut all: Vec<_> = track.samples.iter().collect();
        all.sort_by_key(|s| s.pts);
        let when = |s: &&Sample| s.pts as f64 / f64::from(track.scale);
        (
            all.iter().map(|s| bytes[s.at as usize]).collect(),
            all.iter().map(when).collect(),
        )
    }

    #[test]
    fn starts_anywhere_and_still_loops_over_everything() {
        let dir = std::env::temp_dir().join(format!("wpi-mp4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("a.mp4"), dir.join("b.mp4"));
        std::fs::write(&from, file()).unwrap();
        let movie = Movie::read(&from).unwrap();
        assert_eq!(movie.duration(), 8000);
        assert_eq!(shown(&from, &movie.video).0, [0, 2, 1, 3, 4, 6, 5, 7]);

        // From the picture shown at 6 s: 4 and 6 have to be decoded before.
        let start = movie.start_at(6000);
        assert!(start.first(1e12) < start.first(0.0), "it can play early");
        let whole = |start: Start| {
            let done = start.write(&from, &to, Duration::MAX).unwrap();
            assert!(start.is_whole(done.unwrap().0), "it is small");
        };
        whole(start);
        let quick = std::fs::read(&to).unwrap();
        // The same in pieces, by several processes.
        let start = movie.start_at(6000);
        std::fs::write(&to, &start.head).unwrap();
        let mut done = 0;
        while !start.is_whole(done) {
            let file = File::options().write(true).open(&to).unwrap();
            let mut copier = Copier::new(&start, &from, file, done).unwrap();
            copier.copy(70).unwrap();
            done = copier.done;
        }
        assert_eq!(std::fs::read(&to).unwrap(), quick);
        let turned = Movie::read(&to).unwrap();
        let (order, times) = shown(&to, &turned.video);
        assert_eq!(order[..4], [4, 6, 5, 7]);
        assert_eq!(order[4..10], [0, 2, 1, 3, 4, 6]);
        for (i, at) in [(2, 0.0), (3, 1.0), (4, 2.0), (9, 7.0)] {
            assert!((times[i] - at).abs() < 0.001, "{times:?}");
        }
        assert!((7999..=8001).contains(&turned.duration()));
        let sound = shown(&to, turned.audio.as_ref().unwrap()).0;
        // The first picture shows at 1 s, so 6 s in is the sound of the 7th.
        assert_eq!((sound[0], sound[2], sound.len()), (114, 100, 16));
        // The data only goes forward.
        let at: Vec<u64> = turned.video.samples.iter().map(|s| s.at).collect();
        assert!(at.is_sorted(), "{at:?}");

        // Again over the same copy, and back to the start.
        whole(movie.start_at(0));
        let start = Movie::read(&to).unwrap();
        assert_eq!(shown(&to, &start.video).0, shown(&from, &movie.video).0);
        whole(movie.start_at(99_000));
        assert!(Movie::read(&to).is_some(), "the last picture");
        assert_eq!(std::fs::read(&from).unwrap(), file(), "never changed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_damaged_files() {
        let path = std::env::temp_dir().join(format!("wpi-bad-{}.mp4", std::process::id()));
        let good = file();
        for len in (0..good.len()).step_by(7) {
            std::fs::write(&path, &good[..len]).unwrap();
            assert!(Movie::read(&path).is_none(), "cut at {len}");
        }
        let _ = std::fs::remove_file(&path);
        // Whatever is in there, it must not crash.
        let mut rng = fastrand::Rng::with_seed(3);
        for _ in 0..3000 {
            let mut bad = good[176..].to_vec();
            let at = rng.usize(8..bad.len());
            bad[at] = rng.u8(..);
            if let Some(movie) = Movie::parse(bad, vec![], good.len() as u64) {
                movie.start_at(rng.u64(0..9000));
            }
        }
    }

    /// `WE_VIDEOS=<workshop folder>`: how much of real videos has to be there first.
    #[test]
    #[ignore = "reads the videos of this computer"]
    fn real_videos_start_quickly() {
        let root = std::env::var("WE_VIDEOS").unwrap();
        let mut found = vec![];
        for dir in std::fs::read_dir(root).unwrap().flatten() {
            for file in std::fs::read_dir(dir.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let len = file.metadata().unwrap().len();
                if len > 300 << 20 && file.path().extension().is_some_and(|e| e == "mp4") {
                    found.push((len, file.path()));
                }
            }
        }
        for speed in [12e6, 50e6, 120e6] {
            let (mut waits, mut late) = (vec![], 0);
            for (_, path) in found.iter().step_by((found.len() / 150).max(1)) {
                let Some(movie) = Movie::read(path) else {
                    continue;
                };
                for part in [3, 5, 8] {
                    let start = movie.start_at(movie.duration() * part / 10);
                    let wait = start.first(speed) as f64 / speed / 2.0;
                    late += usize::from(wait > 5.0);
                    waits.push((wait * 1000.0) as u64);
                }
            }
            waits.sort_unstable();
            let at = |p: usize| waits[(waits.len() - 1) * p / 100];
            println!(
                "disk {} MB/s, {} starts: half {} ms, 90% {} ms, 99% {} ms, over 5 s: {late}",
                speed * 2.0 / 1e6,
                waits.len(),
                at(50),
                at(90),
                at(99)
            );
        }
    }
}
