//! What is in an MP4 or a QuickTime film: where its pictures are, when each is
//! shown and how they lie. Not the pictures themselves — those are H.264, and
//! taking them apart is the application's.
//!
//! The file is somebody else's. Every length in it is held against what there
//! is before it is believed, and a table can say no more than the file has
//! room for.

/// Why there is no film to be had of a file.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MovieError {
    #[error("this is no MP4 or QuickTime film")]
    NotAFilm,
    #[error("there are no pictures in this film")]
    NoPictures,
    #[error("this film is in pieces, as it is sent over the net: save it as an ordinary MP4")]
    Fragments,
    #[error("this film is {0}, and only H.264 can be read: save it as an H.264 MP4")]
    Codec(String),
    #[error("this film has more than 8 bits to a colour: save it as an ordinary H.264 MP4")]
    Depth,
    #[error("this film is damaged")]
    Damaged,
}

/// One picture, as it lies in the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packet {
    at: usize,
    len: usize,
    /// Which picture it is, in the order they are shown.
    pub shown: usize,
    /// Whether it can be read without those before it.
    pub key: bool,
}

/// A film's pictures. `packets` is in the order they are read in, which is
/// not the order they are shown in.
#[derive(Clone, Debug, PartialEq)]
pub struct Movie {
    /// In pixels, as they are kept: `turn` is still to be done.
    pub size: [u32; 2],
    /// How many quarters of a turn, clockwise, they have to be given to be
    /// upright. A phone held up films lying down.
    pub turn: u8,
    pub packets: Vec<Packet>,
    /// When each is shown, in seconds from the first, in that order.
    pub times: Vec<f64>,
    /// What the reader has to be told first, in the form it reads.
    pub head: Vec<u8>,
    /// How many bytes tell the length of each part of a packet.
    lengths: usize,
}

/// The largest picture that is read, along either side.
const LARGEST: u32 = 8192;

const START: [u8; 4] = [0, 0, 0, 1];

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let b = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let b = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    let (high, low) = (u32_at(b, at)?, u32_at(b, at.checked_add(4)?)?);
    Some(u64::from(high) << 32 | u64::from(low))
}

/// The boxes one after another in `b`: what each is called and what is in it.
fn boxes(mut b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let name: [u8; 4] = b.get(4..8)?.try_into().ok()?;
        let (head, len) = match u32_at(b, 0)? {
            // To the end of the file.
            0 => (8, b.len()),
            1 => (16, usize::try_from(u64_at(b, 8)?).ok()?),
            len => (8, len as usize),
        };
        let body = b.get(head..len)?;
        b = &b[len..];
        Some((name, body))
    })
}

fn inside<'a>(b: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|(n, _)| n == name).map(|(_, body)| body)
}

/// A table of a box: its rows, each `row` bytes, `at` which they begin. As
/// many as it says, and no more than there are.
fn rows(b: &[u8], at: usize, row: usize) -> Option<impl Iterator<Item = &[u8]>> {
    let many = u32_at(b, at)? as usize;
    Some(b.get(at + 4..)?.chunks_exact(row).take(many))
}

/// What a codec is called by those who have to choose another.
fn codec(name: &[u8; 4]) -> String {
    match name {
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => "H.265 (HEVC)".into(),
        b"av01" => "AV1".into(),
        b"vp09" => "VP9".into(),
        b"mp4v" => "MPEG-4 Part 2".into(),
        b"jpeg" | b"mjpa" | b"mjpb" => "Motion JPEG".into(),
        [b'a', b'p', ..] => "ProRes".into(),
        other => {
            let name = String::from_utf8_lossy(other);
            let plain = |c: &char| c.is_ascii_alphanumeric();
            match name.chars().filter(plain).collect::<String>() {
                name if name.is_empty() => "in an unknown form".into(),
                name => name,
            }
        }
    }
}

/// How a track is turned, by its matrix.
fn turn_of(track: &[u8]) -> Option<u8> {
    let head = inside(track, b"tkhd")?;
    let at = if head.first()? == &1 { 52 } else { 40 };
    let sign = |k: usize| Some((u32_at(head, at + 4 * k)? as i32).signum());
    Some(match [sign(0)?, sign(1)?, sign(3)?, sign(4)?] {
        [0, 1, -1, 0] => 1,
        [-1, 0, 0, -1] => 2,
        [0, -1, 1, 0] => 3,
        _ => 0,
    })
}

/// What of the reader's settings is in an `avcC`: the settings as it reads
/// them, and how many bytes tell a length.
fn settings(avcc: &[u8]) -> Result<(Vec<u8>, usize), MovieError> {
    let get = |at: usize| avcc.get(at).copied().ok_or(MovieError::Damaged);
    // High 10, High 4:2:2 and High 4:4:4: more bits, or more colour, than
    // there is a reader for.
    if matches!(get(1)?, 110 | 122 | 244) {
        return Err(MovieError::Depth);
    }
    let lengths = usize::from(get(4)? & 3) + 1;
    let mut head = Vec::new();
    let mut at = 6;
    for many in [usize::from(get(5)? & 31), usize::MAX] {
        // The second kind's number comes after the first kind.
        let many = match many {
            usize::MAX => {
                at += 1;
                usize::from(get(at - 1)?)
            }
            many => many,
        };
        for _ in 0..many {
            let len = usize::from(u16_at(avcc, at).ok_or(MovieError::Damaged)?);
            let set = avcc.get(at + 2..at + 2 + len);
            head.extend_from_slice(&START);
            head.extend_from_slice(set.ok_or(MovieError::Damaged)?);
            at += 2 + len;
        }
    }
    Ok((head, lengths))
}

impl Movie {
    pub fn read(data: &[u8]) -> Result<Self, MovieError> {
        if data.get(4..8) != Some(b"ftyp") && inside(data, b"moov").is_none() {
            return Err(MovieError::NotAFilm);
        }
        let moov = inside(data, b"moov").ok_or(MovieError::Damaged)?;
        let pictures = |track: &&[u8]| {
            let kind = inside(track, b"mdia").and_then(|m| inside(m, b"hdlr"));
            kind.and_then(|k| k.get(8..12)) == Some(b"vide")
        };
        let tracks = boxes(moov).filter(|(name, _)| name == b"trak");
        let track = tracks.map(|(_, body)| body).find(pictures);
        let track = track.ok_or(MovieError::NoPictures)?;
        let movie = Self::of_track(data, track)?;
        if movie.packets.is_empty() {
            return Err(match inside(data, b"moof") {
                Some(_) => MovieError::Fragments,
                None => MovieError::NoPictures,
            });
        }
        Ok(movie)
    }

    fn of_track(data: &[u8], track: &[u8]) -> Result<Self, MovieError> {
        let damaged = MovieError::Damaged;
        let media = inside(track, b"mdia").ok_or(damaged.clone())?;
        let clock = inside(media, b"mdhd").ok_or(damaged.clone())?;
        let at = if clock.first() == Some(&1) { 20 } else { 12 };
        let ticks = u32_at(clock, at).ok_or(damaged.clone())?.max(1);
        let table = inside(media, b"minf").and_then(|m| inside(m, b"stbl"));
        let table = table.ok_or(damaged.clone())?;

        // What they are in: the first kind there is of it.
        let kinds = inside(table, b"stsd").and_then(|b| b.get(8..));
        let kind = kinds.and_then(|b| boxes(b).next());
        let (name, entry) = kind.ok_or(damaged.clone())?;
        if !matches!(&name, b"avc1" | b"avc3") {
            return Err(MovieError::Codec(codec(&name)));
        }
        let side = |at| u16_at(entry, at).map(u32::from);
        let size = [side(24), side(26)].map(|s| s.unwrap_or(0));
        if size.iter().any(|s| *s == 0 || *s > LARGEST) {
            return Err(damaged);
        }
        let avcc = entry.get(78..).and_then(|b| inside(b, b"avcC"));
        let (head, lengths) = settings(avcc.ok_or(damaged.clone())?)?;

        let packets = places(data.len(), table).ok_or(damaged.clone())?;
        let shown = shown_at(packets.len(), table).ok_or(damaged)?;
        let mut order: Vec<usize> = (0..packets.len()).collect();
        order.sort_by_key(|i| shown[*i]);
        let first = order.first().map_or(0, |i| shown[*i]);
        let times = order.iter().map(|i| shown[*i] - first);
        let times = times.map(|t| t as f64 / f64::from(ticks)).collect();

        // Where there is no word of it, each can be read by itself.
        let keys: Option<Vec<usize>> = inside(table, b"stss").and_then(|b| {
            let keys = rows(b, 4, 4)?.filter_map(|r| u32_at(r, 0));
            Some(keys.map(|k| (k as usize).wrapping_sub(1)).collect())
        });
        let mut packets: Vec<Packet> = packets
            .into_iter()
            .map(|(at, len)| Packet {
                at,
                len,
                shown: 0,
                key: keys.is_none(),
            })
            .collect();
        for (rank, i) in order.into_iter().enumerate() {
            packets[i].shown = rank;
        }
        for key in keys.into_iter().flatten() {
            if let Some(packet) = packets.get_mut(key) {
                packet.key = true;
            }
        }
        // There has to be one to begin with.
        if let Some(first) = packets.first_mut() {
            first.key = true;
        }
        Ok(Self {
            size,
            turn: turn_of(track).unwrap_or(0),
            packets,
            times,
            head,
            lengths,
        })
    }

    /// Its size the right way up.
    pub fn upright(&self) -> [u32; 2] {
        match self.turn % 2 {
            0 => self.size,
            _ => [self.size[1], self.size[0]],
        }
    }

    /// Which picture is shown at `seconds`: the last, when it is over.
    pub fn picture_at(&self, seconds: f64) -> usize {
        // A frame and a picture that are meant for each other are apart by
        // what a number cannot hold.
        let seconds = seconds + 1e-4;
        self.times
            .partition_point(|t| *t <= seconds)
            .saturating_sub(1)
    }

    /// Where to begin reading to come to the picture `shown`.
    pub fn key_before(&self, shown: usize) -> usize {
        let keys = self.packets.iter().enumerate().rev();
        keys.filter(|(_, p)| p.key)
            .find(|(_, p)| p.shown <= shown)
            .map_or(0, |(i, _)| i)
    }

    /// Puts the `i`-th packet into `out` in the form the reader takes, and
    /// what it has to be told before, where it can begin with it. `false` if
    /// it is damaged.
    pub fn packet(&self, data: &[u8], i: usize, out: &mut Vec<u8>) -> bool {
        out.clear();
        let Some(packet) = self.packets.get(i) else {
            return false;
        };
        let end = packet.at.checked_add(packet.len);
        let Some(mut rest) = end.and_then(|end| data.get(packet.at..end)) else {
            return false;
        };
        if packet.key {
            out.extend_from_slice(&self.head);
        }
        while !rest.is_empty() {
            let Some((len, after)) = rest.split_at_checked(self.lengths) else {
                return false;
            };
            let len = len.iter().fold(0usize, |n, b| n << 8 | usize::from(*b));
            let Some((part, after)) = after.split_at_checked(len) else {
                return false;
            };
            out.extend_from_slice(&START);
            out.extend_from_slice(part);
            rest = after;
        }
        true
    }
}

/// Where each packet is in a file of `file` bytes, and how long.
fn places(file: usize, table: &[u8]) -> Option<Vec<(usize, usize)>> {
    let sizes = inside(table, b"stsz")?;
    let (each, many) = (u32_at(sizes, 4)? as usize, u32_at(sizes, 8)? as usize);
    // A picture has at least a byte.
    if many > file {
        return None;
    }
    let size = |i: usize| match each {
        0 => u32_at(sizes, 12 + 4 * i).map(|s| s as usize),
        each => Some(each),
    };
    let chunks: Vec<usize> = match (inside(table, b"stco"), inside(table, b"co64")) {
        (Some(b), _) => rows(b, 4, 4)?
            .filter_map(|r| u32_at(r, 0).map(|at| at as usize))
            .collect(),
        (_, Some(b)) => rows(b, 4, 8)?
            .filter_map(|r| usize::try_from(u64_at(r, 0)?).ok())
            .collect(),
        _ => return None,
    };
    // From which chunk on there are how many in each.
    let runs: Vec<(usize, usize)> = rows(inside(table, b"stsc")?, 4, 12)?
        .filter_map(|r| Some((u32_at(r, 0)? as usize, u32_at(r, 4)? as usize)))
        .collect();
    let mut out = Vec::with_capacity(many);
    let mut run = 0;
    for (k, chunk) in chunks.into_iter().enumerate() {
        while runs.get(run + 1).is_some_and(|(first, _)| *first <= k + 1) {
            run += 1;
        }
        let mut at = chunk;
        for _ in 0..runs.get(run)?.1 {
            if out.len() == many {
                return Some(out);
            }
            let len = size(out.len())?;
            let end = at.checked_add(len)?;
            if end > file {
                return None;
            }
            out.push((at, len));
            at = end;
        }
    }
    Some(out)
}

/// When each of `many` packets is shown, in the film's own ticks.
fn shown_at(many: usize, table: &[u8]) -> Option<Vec<i64>> {
    let mut out = Vec::with_capacity(many);
    let mut now = 0i64;
    for r in rows(inside(table, b"stts")?, 4, 8)? {
        let (times, long) = (u32_at(r, 0)?, u32_at(r, 4)?);
        for _ in 0..times {
            if out.len() == many {
                break;
            }
            out.push(now);
            now += i64::from(long);
        }
    }
    // A table that is too short: the rest come one tick after another.
    while out.len() < many {
        out.push(now);
        now += 1;
    }
    // How much later than it is read each is shown.
    if let Some(b) = inside(table, b"ctts") {
        let mut each = out.iter_mut();
        'all: for r in rows(b, 4, 8)? {
            let (times, later) = (u32_at(r, 0)?, u32_at(r, 4)? as i32);
            for _ in 0..times {
                match each.next() {
                    Some(t) => *t += i64::from(later),
                    None => break 'all,
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
        out.extend_from_slice(name);
        out.extend_from_slice(body);
        out
    }

    fn words(of: &[u32]) -> Vec<u8> {
        of.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    /// A film of four pictures at 10 a second, the third read before the
    /// second, filmed lying down.
    fn film(codec: &[u8; 4]) -> Vec<u8> {
        // Each packet is one part of 2 bytes, with a length of 4 before it.
        let pictures: Vec<u8> = (0..4).flat_map(|i| [0, 0, 0, 2, 0x65, i]).collect();
        let mut data = boxed(b"ftyp", b"isom\0\0\0\0");
        let begins = data.len() as u32 + 8;
        data.extend(boxed(b"mdat", &pictures));

        let mut entry = vec![0; 78];
        entry[24..28].copy_from_slice(&[0, 64, 0, 32]);
        let avcc = [1, 66, 0, 30, 0xff, 0xe1, 0, 2, 0x67, 1, 1, 0, 2, 0x68, 2];
        entry.extend(boxed(b"avcC", &avcc));
        let mut kinds = words(&[0, 1]);
        kinds.extend(boxed(codec, &entry));
        let table = [
            boxed(b"stsd", &kinds),
            boxed(b"stts", &words(&[0, 1, 4, 100])),
            boxed(b"ctts", &words(&[0, 4, 1, 100, 1, 200, 1, 0, 1, 100])),
            boxed(b"stsz", &words(&[0, 6, 4])),
            // Two in each chunk.
            boxed(b"stsc", &words(&[0, 1, 1, 2, 1])),
            boxed(b"stco", &words(&[0, 2, begins, begins + 12])),
            boxed(b"stss", &words(&[0, 1, 1])),
        ];
        let mut head = vec![0; 40];
        head.extend(words(&[
            0,
            0x1_0000,
            0,
            0xffff_0000,
            0,
            0,
            0,
            0,
            0x4000_0000,
        ]));
        let media = [
            boxed(b"mdhd", &words(&[0, 0, 0, 1000, 400, 0])),
            boxed(b"hdlr", b"\0\0\0\0\0\0\0\0vide"),
            boxed(b"minf", &boxed(b"stbl", &table.concat())),
        ];
        let track = [boxed(b"tkhd", &head), boxed(b"mdia", &media.concat())];
        data.extend(boxed(b"moov", &boxed(b"trak", &track.concat())));
        data
    }

    #[test]
    fn a_films_pictures_are_found_and_put_in_order() {
        let data = film(b"avc1");
        let movie = Movie::read(&data).unwrap();
        assert_eq!((movie.size, movie.turn), ([64, 32], 1));
        assert_eq!(movie.upright(), [32, 64]);
        let shown: Vec<_> = movie.packets.iter().map(|p| p.shown).collect();
        assert_eq!(shown, [0, 2, 1, 3]);
        assert_eq!(movie.times, [0.0, 0.1, 0.2, 0.3]);
        let at = [-1.0, 0.0, 0.0999999, 0.15, 9.0].map(|t| movie.picture_at(t));
        assert_eq!(at, [0, 0, 1, 1, 3]);
        assert_eq!(movie.key_before(3), 0);
        let mut out = Vec::new();
        assert!(movie.packet(&data, 0, &mut out));
        assert_eq!(
            out,
            [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 0]
        );
        assert!(movie.packet(&data, 3, &mut out));
        assert_eq!(out, [0, 0, 0, 1, 0x65, 3]);
        assert!(!movie.packet(&data, 4, &mut out));
    }

    #[test]
    fn what_cannot_be_read_is_told_by_its_name() {
        let why = |data: &[u8]| Movie::read(data).unwrap_err();
        assert_eq!(
            why(&film(b"hvc1")),
            MovieError::Codec("H.265 (HEVC)".into())
        );
        assert_eq!(why(b"RIFF....WAVE"), MovieError::NotAFilm);
        assert_eq!(why(b""), MovieError::NotAFilm);
        let only = boxed(b"ftyp", b"isom");
        assert_eq!(why(&only), MovieError::Damaged);
    }

    #[test]
    fn a_damaged_one_is_never_the_end_of_it() {
        let whole = film(b"avc1");
        for end in 0..whole.len() {
            let _ = Movie::read(&whole[..end]);
        }
        let mut out = Vec::new();
        for at in 0..whole.len() {
            for with in [0, 0x7f, 0xff] {
                let mut data = whole.clone();
                data[at] = with;
                if let Ok(movie) = Movie::read(&data) {
                    for i in 0..movie.packets.len() {
                        movie.packet(&data, i, &mut out);
                    }
                    movie.key_before(movie.picture_at(0.2));
                }
            }
        }
    }
}
