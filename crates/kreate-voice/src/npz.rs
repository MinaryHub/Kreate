//! NumPy's `.npz`: a zip of arrays, each with a line that says what it is.

use std::io::{Read, Seek};
use std::path::Path;

/// More numbers than any table of the model has.
const MOST: usize = 50_000_000;

pub struct Npz<R> {
    zip: zip::ZipArchive<R>,
}

/// One array's numbers, row after row, and how many rows and columns.
pub struct Array {
    pub shape: Vec<usize>,
    kind: String,
    bytes: Vec<u8>,
}

impl Npz<std::fs::File> {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path);
        let file = file.map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::new(file)
    }
}

impl<R: Read + Seek> Npz<R> {
    pub fn new(file: R) -> Result<Self, String> {
        let zip = zip::ZipArchive::new(file).map_err(|e| format!("a damaged table: {e}"))?;
        Ok(Self { zip })
    }

    pub fn array(&mut self, name: &str) -> Result<Array, String> {
        let damaged = || format!("a damaged table: {name}");
        let mut entry = self
            .zip
            .by_name(&format!("{name}.npy"))
            .map_err(|_| format!("the model has no {name}"))?;
        let mut start = [0; 10];
        entry.read_exact(&mut start).map_err(|_| damaged())?;
        if &start[..6] != b"\x93NUMPY" || start[6] != 1 {
            return Err(damaged());
        }
        let mut head = vec![0; usize::from(u16::from_le_bytes([start[8], start[9]]))];
        entry.read_exact(&mut head).map_err(|_| damaged())?;
        let head = String::from_utf8_lossy(&head).into_owned();
        // `{'descr': '<f4', 'fortran_order': False, 'shape': (24002, 3), }`
        let after = |key: &str| head.split_once(key).map(|(_, rest)| rest);
        let kind = after("'descr':").and_then(|rest| rest.split('\'').nth(1));
        let kind = kind.ok_or_else(damaged)?.to_string();
        if !after("'fortran_order':").is_some_and(|rest| rest.trim_start().starts_with("False")) {
            return Err(damaged());
        }
        let shape = after("'shape':")
            .and_then(|rest| rest.split_once('(')?.1.split_once(')'))
            .ok_or_else(damaged)?
            .0;
        let shape: Result<Vec<usize>, _> = shape
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::parse)
            .collect();
        let shape = shape.map_err(|_| damaged())?;
        let each: usize = kind[kind.len().min(2)..].parse().map_err(|_| damaged())?;
        let count = shape.iter().try_fold(1usize, |n, d| n.checked_mul(*d));
        let count = count.filter(|n| *n <= MOST).ok_or_else(damaged)?;
        let mut bytes = Vec::new();
        let size = (count * each) as u64;
        entry
            .take(size)
            .read_to_end(&mut bytes)
            .map_err(|_| damaged())?;
        if bytes.len() as u64 != size {
            return Err(damaged());
        }
        Ok(Array { shape, kind, bytes })
    }

    /// The numbers of an array that is `shape`, whatever they are stored as.
    pub fn numbers(&mut self, name: &str, shape: &[usize]) -> Result<Vec<f32>, String> {
        let array = self.array(name)?;
        if array.shape != shape {
            return Err(format!("the model's {name} is {:?}", array.shape));
        }
        array.floats()
    }
}

impl Array {
    pub fn floats(&self) -> Result<Vec<f32>, String> {
        let four = |b: &[u8]| [b[0], b[1], b[2], b[3]];
        let all = |each: usize, one: &dyn Fn(&[u8]) -> f32| {
            Ok(self.bytes.chunks_exact(each).map(one).collect())
        };
        match self.kind.as_str() {
            "<f4" => all(4, &|b| f32::from_le_bytes(four(b))),
            "<f8" => all(8, &|b| {
                f64::from_le_bytes(b.try_into().expect("eight")) as f32
            }),
            "<i4" => all(4, &|b| i32::from_le_bytes(four(b)) as f32),
            kind => Err(format!("a table of {kind}")),
        }
    }

    pub fn wholes(&self) -> Result<Vec<usize>, String> {
        match self.kind.as_str() {
            "<i4" => {
                let whole = |b: &[u8; 4]| {
                    let n = i32::from_le_bytes(*b);
                    usize::try_from(n).map_err(|_| "a table with a negative place".to_string())
                };
                self.bytes.as_chunks().0.iter().map(whole).collect()
            }
            kind => Err(format!("a table of {kind}")),
        }
    }

    pub fn words(&self) -> Result<Vec<String>, String> {
        let each = self.kind.strip_prefix("|S").and_then(|n| n.parse().ok());
        let each: usize = each
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("a table of {}", self.kind))?;
        let word = |b: &[u8]| {
            let word = String::from_utf8_lossy(b);
            word.trim_end_matches('\0').to_string()
        };
        Ok(self.bytes.chunks_exact(each).map(word).collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    /// An `.npz` of arrays: the name, how it is stored, its shape and bytes.
    pub fn npz(arrays: &[(&str, &str, &str, Vec<u8>)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, kind, shape, bytes) in arrays {
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(format!("{name}.npy"), options).unwrap();
            let head =
                format!("{{'descr': '{kind}', 'fortran_order': False, 'shape': {shape}, }}\n");
            zip.write_all(b"\x93NUMPY\x01\x00").unwrap();
            zip.write_all(&(head.len() as u16).to_le_bytes()).unwrap();
            zip.write_all(head.as_bytes()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    pub fn floats(all: &[f32]) -> Vec<u8> {
        all.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    #[test]
    fn arrays_are_read_out_of_it() {
        let whole: Vec<u8> = [7i32, 0].iter().flat_map(|n| n.to_le_bytes()).collect();
        let file = npz(&[
            ("a", "<f4", "(2, 1)", floats(&[1.5, -2.0])),
            ("b", "<i4", "(2,)", whole),
            ("c", "|S3", "(2,)", b"ab\0cde".to_vec()),
            ("short", "<f4", "(9, 9)", floats(&[1.0])),
        ]);
        let mut file = Npz::new(Cursor::new(file)).unwrap();
        assert_eq!(file.numbers("a", &[2, 1]).unwrap(), [1.5, -2.0]);
        assert!(file.numbers("a", &[1, 2]).is_err());
        assert_eq!(file.array("b").unwrap().wholes().unwrap(), [7, 0]);
        assert_eq!(file.array("c").unwrap().words().unwrap(), ["ab", "cde"]);
        assert!(file.array("short").is_err());
        assert!(file.array("none").is_err());
        assert!(Npz::new(Cursor::new(b"no zip".to_vec())).is_err());
    }
}
