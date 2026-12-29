//! meshopt's compression of a glTF's numbers, undone.
//!
//! Written from the text of `KHR_meshopt_compression` — its two appendices,
//! the bitstream and the filters — and held against meshoptimizer's own
//! decoder where the two could be read differently. `EXT_meshopt_compression`
//! is the same with the first version of the attributes alone.
//!
//! What is compressed says nowhere how long it is, so a stream is right only
//! if it ends where the numbers do. Whatever does not is `None`, and nothing
//! here reads past the end of anything.

/// What is left of a stream.
struct Stream<'a>(&'a [u8]);

impl<'a> Stream<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    /// Seven bits a byte, the lowest first, for as long as the eighth is set.
    fn varint(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for i in 0..5 {
            let byte = self.byte()?;
            value |= u32::from(byte & 0x7f) << (7 * i);
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
}

/// Elements in a group, which is packed in as many bits as it needs.
const GROUP: usize = 16;
/// The most elements in a block, and the most bytes.
const BLOCK: usize = 256;
const BLOCK_BYTES: usize = 8192;

/// `count` elements of `stride` bytes each.
pub(super) fn attributes(data: &[u8], count: usize, stride: usize) -> Option<Vec<u8>> {
    if !(4..=256).contains(&stride) || !stride.is_multiple_of(4) {
        return None;
    }
    let (&head, rest) = data.split_first()?;
    let newer = match head {
        0xa0 => false,
        0xa1 => true,
        _ => return None,
    };
    let channels = stride / 4;
    // At the end, what the first element differs from, and how each four
    // bytes of an element differ: padded, for decoders that read ahead.
    let tail = stride + if newer { channels } else { 0 };
    let body = rest
        .len()
        .checked_sub(tail.max(if newer { 24 } else { 32 }))?;
    let (first, modes) = rest[rest.len() - tail..].split_at(stride);
    let mut stream = Stream(&rest[..body]);
    let mut last = first.to_vec();

    let most = ((BLOCK_BYTES / stride) & !(GROUP - 1)).min(BLOCK);
    // No block is less than a byte a channel: known before there is room
    // made for what is said to be in them.
    if count.div_ceil(most) > body / channels {
        return None;
    }
    let mut out = vec![0u8; count.checked_mul(stride)?];
    // The differences of one channel, byte by byte.
    let mut parts = [[0u8; BLOCK]; 4];
    for block in out.chunks_mut(most * stride) {
        let here = block.len() / stride;
        let control = stream.take(if newer { channels } else { 0 })?;
        for channel in 0..channels {
            for (k, part) in parts.iter_mut().enumerate() {
                let control = control.get(channel).map(|c| c >> (2 * k) & 3);
                let widths = match control {
                    None => [0, 2, 4, 8],
                    Some(0) => [0, 1, 2, 4],
                    Some(1) => [1, 2, 4, 8],
                    Some(2) => {
                        part.fill(0);
                        continue;
                    }
                    Some(_) => {
                        part[..here].copy_from_slice(stream.take(here)?);
                        continue;
                    }
                };
                let groups = here.div_ceil(GROUP);
                let head = stream.take(groups.div_ceil(4))?;
                for (g, into) in part.as_chunks_mut::<GROUP>().0[..groups]
                    .iter_mut()
                    .enumerate()
                {
                    let width = widths[usize::from(head[g / 4] >> (2 * (g % 4)) & 3)];
                    group(&mut stream, width, into)?;
                }
            }
            let mode = modes.get(channel).copied().unwrap_or(0);
            let was = &mut last[4 * channel..][..4];
            undiffer(block, stride, 4 * channel, &parts, mode, was)?;
        }
    }
    stream.0.is_empty().then_some(out)
}

/// Sixteen bytes in `width` bits each. The largest number of that width says
/// that the byte itself comes after them.
fn group(stream: &mut Stream, width: u32, into: &mut [u8; GROUP]) -> Option<()> {
    if width == 0 {
        into.fill(0);
        return Some(());
    }
    if width == 8 {
        into.copy_from_slice(stream.take(GROUP)?);
        return Some(());
    }
    let packed = stream.take(2 * width as usize)?;
    let each = 8 / width as usize;
    let full = (1u8 << width) - 1;
    for (i, out) in into.iter_mut().enumerate() {
        // Single bits from the lowest up, the wider ones from the highest
        // down.
        let place = (i % each) as u32;
        let shift = match width {
            1 => place,
            _ => 8 - width * (place + 1),
        };
        let v = packed[i / each] >> shift & full;
        *out = if v == full { stream.byte()? } else { v };
    }
    Some(())
}

/// Adds up the differences of one channel, the four bytes at `at` of each
/// element, from what the element before them had.
fn undiffer(
    block: &mut [u8],
    stride: usize,
    at: usize,
    parts: &[[u8; BLOCK]; 4],
    mode: u8,
    was: &mut [u8],
) -> Option<()> {
    let elements = block.chunks_exact_mut(stride).enumerate();
    match (mode & 15, mode >> 4) {
        (0, 0) => {
            for (i, element) in elements {
                for (k, part) in parts.iter().enumerate() {
                    let d = part[i];
                    was[k] = was[k].wrapping_add(d >> 1 ^ (d & 1).wrapping_neg());
                }
                element[at..at + 4].copy_from_slice(was);
            }
        }
        (1, 0) => {
            for (i, element) in elements {
                for k in [0, 2] {
                    let d = u16::from_le_bytes([parts[k][i], parts[k + 1][i]]);
                    let v = u16::from_le_bytes([was[k], was[k + 1]])
                        .wrapping_add(d >> 1 ^ (d & 1).wrapping_neg());
                    was[k..k + 2].copy_from_slice(&v.to_le_bytes());
                }
                element[at..at + 4].copy_from_slice(was);
            }
        }
        (2, turn) => {
            for (i, element) in elements {
                let d = u32::from_le_bytes([parts[0][i], parts[1][i], parts[2][i], parts[3][i]]);
                let v = u32::from_le_bytes([was[0], was[1], was[2], was[3]]);
                let v = v ^ d.rotate_right(turn.into());
                was.copy_from_slice(&v.to_le_bytes());
                element[at..at + 4].copy_from_slice(was);
            }
        }
        _ => return None,
    }
    Some(())
}

/// The last sixteen of something, the newest first.
struct Recent<T> {
    ring: [T; 16],
    next: usize,
}

impl<T: Copy + Default> Recent<T> {
    fn new() -> Self {
        Recent {
            ring: [T::default(); 16],
            next: 0,
        }
    }

    fn push(&mut self, it: T) {
        self.ring[self.next] = it;
        self.next = (self.next + 1) % 16;
    }

    fn get(&self, back: u8) -> T {
        self.ring[(self.next + 15 - usize::from(back & 15)) % 16]
    }
}

/// The corners of a list of triangles, `count` of them.
pub(super) fn triangles(data: &[u8], count: usize) -> Option<Vec<u32>> {
    let (&head, rest) = data.split_first()?;
    if head != 0xe1 || !count.is_multiple_of(3) {
        return None;
    }
    let body = rest.len().checked_sub(16)?;
    let (rest, pairs) = rest.split_at(body);
    let mut stream = Stream(rest);
    let codes = stream.take(count / 3)?;

    let mut edges = Recent::<(u32, u32)>::new();
    let mut corners = Recent::<u32>::new();
    let (mut next, mut last) = (0u32, 0u32);
    let fresh = |next: &mut u32| {
        let it = *next;
        *next = next.wrapping_add(1);
        it
    };
    let told = |stream: &mut Stream, last: &mut u32| {
        let v = stream.varint()?;
        *last = last.wrapping_add(v >> 1 ^ (v & 1).wrapping_neg());
        Some(*last)
    };
    let mut out = Vec::with_capacity(count);
    for &code in codes {
        let (x, y) = (code >> 4, code & 15);
        if x < 15 {
            // On an edge there has just been.
            let (a, b) = edges.get(x);
            let c = match y {
                0 => fresh(&mut next),
                1..=12 => corners.get(y),
                13 | 14 => {
                    last = last.wrapping_add(if y == 13 { u32::MAX } else { 1 });
                    last
                }
                _ => told(&mut stream, &mut last)?,
            };
            edges.push((c, b));
            edges.push((a, c));
            if !(1..=12).contains(&y) {
                corners.push(c);
            }
            out.extend([a, b, c]);
            continue;
        }
        // On its own, its second and third corners told in half a byte each:
        // the next there is, one there has just been, or in full.
        let pair = match y {
            14 | 15 => stream.byte()?,
            _ => pairs[usize::from(y)],
        };
        if y >= 14 && pair == 0 {
            next = 0;
        }
        let a = match y {
            15 => told(&mut stream, &mut last)?,
            _ => fresh(&mut next),
        };
        let mut other = |half: u8, corners: &Recent<u32>| match half {
            0 => Some((fresh(&mut next), true)),
            15 if y < 14 => None,
            15 => told(&mut stream, &mut last).map(|v| (v, true)),
            _ => Some((corners.get(half - 1), false)),
        };
        let (b, b_new) = other(pair >> 4, &corners)?;
        let (c, c_new) = other(pair & 15, &corners)?;
        edges.push((b, a));
        edges.push((c, b));
        edges.push((a, c));
        corners.push(a);
        for (it, new) in [(b, b_new), (c, c_new)] {
            if new {
                corners.push(it);
            }
        }
        out.extend([a, b, c]);
    }
    stream.0.is_empty().then_some(out)
}

/// Numbers that go up and down a little, `count` of them, by two trails.
pub(super) fn indices(data: &[u8], count: usize) -> Option<Vec<u32>> {
    let (&head, rest) = data.split_first()?;
    if head != 0xd1 {
        return None;
    }
    let body = rest.len().checked_sub(4)?;
    let mut stream = Stream(&rest[..body]);
    // No fewer than a byte each: known before there is room made for them.
    if count > body {
        return None;
    }
    let mut last = [0u32; 2];
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let v = stream.varint()?;
        let trail = &mut last[(v & 1) as usize];
        *trail = trail.wrapping_add(v >> 2 ^ (v >> 1 & 1).wrapping_neg());
        out.push(*trail);
    }
    stream.0.is_empty().then_some(out)
}

/// A number of a whole-number type as wide as `N` bytes, and what the largest
/// of them stands for.
trait Whole<const N: usize>: Copy {
    const MOST: f32;
    const FULL: f32;
    fn signed(bytes: [u8; N]) -> i32;
    fn unsigned(bytes: [u8; N]) -> i32;
    fn bytes(value: f32) -> [u8; N];
    fn full_bytes(value: f32) -> [u8; N];
}

#[derive(Clone, Copy)]
struct Eight;
#[derive(Clone, Copy)]
struct Sixteen;

impl Whole<1> for Eight {
    const MOST: f32 = 127.0;
    const FULL: f32 = 255.0;
    fn signed(b: [u8; 1]) -> i32 {
        i8::from_le_bytes(b).into()
    }
    fn unsigned(b: [u8; 1]) -> i32 {
        b[0].into()
    }
    fn bytes(value: f32) -> [u8; 1] {
        (value.round() as i8).to_le_bytes()
    }
    fn full_bytes(value: f32) -> [u8; 1] {
        [value.round() as u8]
    }
}

impl Whole<2> for Sixteen {
    const MOST: f32 = 32767.0;
    const FULL: f32 = 65535.0;
    fn signed(b: [u8; 2]) -> i32 {
        i16::from_le_bytes(b).into()
    }
    fn unsigned(b: [u8; 2]) -> i32 {
        u16::from_le_bytes(b).into()
    }
    fn bytes(value: f32) -> [u8; 2] {
        (value.round() as i16).to_le_bytes()
    }
    fn full_bytes(value: f32) -> [u8; 2] {
        (value.round() as u16).to_le_bytes()
    }
}

/// Undoes what was done to the elements before they were compressed. `None`
/// for a filter there is not, or one that is not for elements of this size.
pub(super) fn unfilter(filter: &str, data: &mut [u8], stride: usize) -> Option<()> {
    match (filter, stride) {
        ("NONE", _) => {}
        ("OCTAHEDRAL", 4) => octahedral::<1, Eight>(data),
        ("OCTAHEDRAL", 8) => octahedral::<2, Sixteen>(data),
        ("QUATERNION", 8) => quaternion(data),
        ("EXPONENTIAL", _) => exponential(data),
        ("COLOR", 4) => color::<1, Eight>(data),
        ("COLOR", 8) => color::<2, Sixteen>(data),
        _ => return None,
    }
    Some(())
}

/// A direction, from where it meets an octahedron folded flat.
fn octahedral<const N: usize, W: Whole<N>>(data: &mut [u8]) {
    for v in data.as_chunks_mut::<N>().0.as_chunks_mut::<4>().0 {
        let one = W::signed(v[2]) as f32;
        let (x, y) = (W::signed(v[0]) as f32 / one, W::signed(v[1]) as f32 / one);
        let z = 1.0 - x.abs() - y.abs();
        let t = z.min(0.0);
        let (x, y) = (x + t.abs().copysign(-x), y + t.abs().copysign(-y));
        let scale = W::MOST / (x * x + y * y + z * z).sqrt();
        (v[0], v[1], v[2]) = (
            W::bytes(x * scale),
            W::bytes(y * scale),
            W::bytes(z * scale),
        );
    }
}

/// A turn, from three of its four numbers and which is the one left out.
fn quaternion(data: &mut [u8]) {
    for v in data.as_chunks_mut::<2>().0.as_chunks_mut::<4>().0 {
        let [x, y, z, how] = v.map(i16::from_le_bytes);
        let scale = std::f32::consts::FRAC_1_SQRT_2 / f32::from(how | 3);
        let [x, y, z] = [x, y, z].map(|n| f32::from(n) * scale);
        let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
        let left_out = (how & 3) as usize;
        for (i, n) in [w, x, y, z].into_iter().enumerate() {
            v[(left_out + i) % 4] = Sixteen::bytes(n * 32767.0);
        }
    }
}

/// A number, from a whole one and the power of two it is taken times.
fn exponential(data: &mut [u8]) {
    for v in data.as_chunks_mut::<4>().0 {
        let packed = i32::from_le_bytes(*v);
        let (power, whole) = (packed >> 24, packed << 8 >> 8);
        *v = (2f32.powi(power) * whole as f32).to_le_bytes();
    }
}

/// A colour, from how light it is and which way it leans.
fn color<const N: usize, W: Whole<N>>(data: &mut [u8]) {
    for v in data.as_chunks_mut::<N>().0.as_chunks_mut::<4>().0 {
        let (y, alpha) = (W::unsigned(v[0]), W::unsigned(v[3]));
        let (co, cg) = (W::signed(v[1]), W::signed(v[2]));
        let most = (1i32 << (32 - alpha.leading_zeros())) - 1;
        let a = alpha & most >> 1;
        let a = a << 1 | a & 1;
        let scale = W::FULL / most as f32;
        let rgba = [y + co - cg, y + cg, y - co - cg, a];
        *v = rgba.map(|n| W::full_bytes(n as f32 * scale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The specification's own example of sixteen differences in four bits.
    #[test]
    fn a_group_reads_as_the_specification_says() {
        let packed = [0x17, 0x5f, 0xf0, 0xbc, 0x77, 0xa9, 0x21, 0x00, 0x34, 0xb5];
        let mut stream = Stream(&packed);
        let mut out = [0u8; GROUP];
        group(&mut stream, 4, &mut out).expect("read");
        let steps = out.map(|d| (d >> 1 ^ (d & 1).wrapping_neg()) as i8);
        let expected = [-1, -4, -3, 26, -91, 0, -6, 6, -4, -4, 5, -5, 1, -1, 0, 0];
        assert_eq!(steps, expected);
        assert!(stream.0.is_empty());
    }

    #[test]
    fn what_meshoptimizer_writes_reads_back() {
        // A sheet with a wave in it, as a mesh would have it.
        let (w, h) = (61u32, 37u32);
        let mut vertices: Vec<[f32; 4]> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let z = (x as f32 * 0.3).sin() * (y as f32 * 0.2).cos();
                vertices.push([x as f32, y as f32, z, (x * y) as f32 * 0.5]);
            }
        }
        let mut corners: Vec<u32> = Vec::new();
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let i = y * w + x;
                corners.extend([i, i + 1, i + w, i + w, i + 1, i + w + 1]);
            }
        }
        let packed = meshopt::encode_vertex_buffer(&vertices).expect("packed");
        let plain: &[u8] = bytemuck::cast_slice(&vertices);
        assert!(packed.len() < plain.len());
        let read = attributes(&packed, vertices.len(), 16);
        assert!(read.as_deref() == Some(plain));

        // It may begin a triangle at another of its corners.
        let packed = meshopt::encode_index_buffer(&corners, vertices.len()).expect("packed");
        let read = triangles(&packed, corners.len()).expect("read");
        assert_eq!(read.len(), corners.len());
        for (a, b) in read.chunks(3).zip(corners.chunks(3)) {
            let turns = [0, 1, 2].map(|k| [b[k], b[(k + 1) % 3], b[(k + 2) % 3]]);
            assert!(turns.iter().any(|t| t == a), "{a:?} for {b:?}");
        }

        // Cut short, or with something after it, it is not one.
        assert_eq!(triangles(&packed[..packed.len() - 1], corners.len()), None);
        assert_eq!(triangles(&packed, corners.len() - 3), None);
    }

    #[test]
    fn numbers_by_two_trails() {
        // 5, 6 by the first; 1000 by the second; 7 by the first again; 998.
        let mut packed = vec![0xd1];
        for (step, trail) in [(5i32, 0u32), (1, 0), (1000, 1), (1, 0), (-2, 1)] {
            let zigzag = ((step << 1) ^ (step >> 31)) as u32;
            let mut v = zigzag << 1 | trail;
            while v >= 0x80 {
                packed.push(v as u8 | 0x80);
                v >>= 7;
            }
            packed.push(v as u8);
        }
        packed.extend([0; 4]);
        assert_eq!(indices(&packed, 5), Some(vec![5, 6, 1000, 7, 998]));
        assert_eq!(indices(&packed, 4), None);
        assert_eq!(indices(&packed, usize::MAX), None);
    }

    #[test]
    fn filters_give_back_what_went_in() {
        // Straight up, and down and to the side, in ten bits.
        let mut up: Vec<u8> = [0i16, 0, 511, 7, 511, -511, 511, 0]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        unfilter("OCTAHEDRAL", &mut up, 8).expect("done");
        let up: Vec<i16> = up
            .as_chunks()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        assert_eq!(up[..4], [0, 0, 32767, 7]);
        assert_eq!((up[4], up[5]), (0, 0));
        assert_eq!(up[6], -32767);

        // No turn: three nothings, the fourth left out.
        let mut still: Vec<u8> = [0i16, 0, 0, 2047 & !3 | 3]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        unfilter("QUATERNION", &mut still, 8).expect("done");
        let still = still
            .as_chunks()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect::<Vec<_>>();
        assert_eq!(still, [0, 0, 0, 32767]);

        // Three times two to the minus one, and minus five times two squared.
        let mut numbers: Vec<u8> = [(-1i32) << 24 | 3, 2 << 24 | (-5 & 0xff_ffff)]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        unfilter("EXPONENTIAL", &mut numbers, 4).expect("done");
        assert_eq!(numbers[..4], 1.5f32.to_le_bytes());
        assert_eq!(numbers[4..], (-20f32).to_le_bytes());

        // White, all of it there, in eight bits: as light as can be, leaning
        // no way, and a one before the seven bits that say how solid.
        let mut white = [255, 0, 0, 0xff];
        unfilter("COLOR", &mut white, 4).expect("done");
        assert_eq!(white, [255; 4]);

        assert_eq!(unfilter("COLOR", &mut [0; 12], 12), None);
        assert_eq!(unfilter("SOMETHING", &mut [0; 4], 4), None);
    }

    #[test]
    fn a_damaged_stream_is_refused_and_not_followed() {
        let numbers: Vec<[f32; 3]> = (0..500).map(|i| [i as f32, 0.0, 1.0]).collect();
        let packed = meshopt::encode_vertex_buffer(&numbers).expect("packed");
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut roll = |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % most as u64) as usize
        };
        for _ in 0..4000 {
            let mut bad = packed.clone();
            for _ in 0..1 + roll(4) {
                let at = roll(bad.len());
                bad[at] = roll(256) as u8;
            }
            bad.truncate(roll(bad.len()) + 1);
            let _ = attributes(&bad, 500, 12);
            bad[0] = 0xe1;
            let _ = triangles(&bad, 3 * roll(200));
            bad[0] = 0xd1;
            let _ = indices(&bad, roll(600));
        }
    }
}
