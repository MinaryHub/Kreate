//! What there is to fetch before a voice can be made into a face, and where
//! it is once it has been.
//!
//! Two things, neither of them a part of Kreate: ONNX Runtime, Microsoft's,
//! which runs networks, and Audio2Face-3D v3.0, NVIDIA's, the network with its
//! tables. Each file is named here with its size and its SHA-256, so what is
//! fetched is what this was made with and nothing else. The fetching itself
//! is the application's: nothing here goes on the network.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Something to fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The file it becomes, in the kit's folder.
    pub name: &'static str,
    pub url: &'static str,
    /// How long what is fetched is, and what it adds up to.
    pub bytes: u64,
    pub sha256: &'static str,
    /// Where `name` is in it, when what is fetched is an archive.
    pub inside: Option<&'static str>,
}

/// The network's file.
pub const NETWORK: &str = "network.onnx";

/// The licence NVIDIA gives the network under, and Microsoft the library.
pub const NETWORK_LICENSE: &str =
    "https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/";
pub const RUNTIME_LICENSE: &str = "https://github.com/microsoft/onnxruntime/blob/v1.23.2/LICENSE";

/// What NVIDIA asks to be said wherever its network is.
pub const NOTICE: &str = "Licensed by NVIDIA Corporation under the NVIDIA Open Model License.\n";

macro_rules! runtime {
    ($file:literal, $library:literal, $bytes:literal, $sha256:literal) => {
        Some(Piece {
            name: $library,
            url: concat!(
                "https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/",
                $file
            ),
            bytes: $bytes,
            sha256: $sha256,
            inside: Some(concat!("lib/", $library)),
        })
    };
}

/// The library, for the computer this was built for; `None` where Microsoft
/// makes none.
const RUNTIME: Option<Piece> = if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    runtime!(
        "onnxruntime-win-x64-1.23.2.zip",
        "onnxruntime.dll",
        78_127_794,
        "0b38df9af21834e41e73d602d90db5cb06dbd1ca618948b8f1d66d607ac9f3cd"
    )
} else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
    runtime!(
        "onnxruntime-win-arm64-1.23.2.zip",
        "onnxruntime.dll",
        78_932_411,
        "1cfe88b6435df3b5fb0e9f6bd7d6f5df1e887b6174de7f6e2a47bab956f3f168"
    )
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    runtime!(
        "onnxruntime-linux-x64-1.23.2.tgz",
        "libonnxruntime.so.1.23.2",
        8_309_231,
        "1fa4dcaef22f6f7d5cd81b28c2800414350c10116f5fdd46a2160082551c5f9b"
    )
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    runtime!(
        "onnxruntime-linux-aarch64-1.23.2.tgz",
        "libonnxruntime.so.1.23.2",
        7_254_068,
        "7c63c73560ed76b1fac6cff8204ffe34fe180e70d6582b5332ec094810241e5c"
    )
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    runtime!(
        "onnxruntime-osx-arm64-1.23.2.tgz",
        "libonnxruntime.1.23.2.dylib",
        9_999_931,
        "b4d513ab2b26f088c66891dbbc1408166708773d7cc4163de7bdca0e9bbb7856"
    )
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    runtime!(
        "onnxruntime-osx-x86_64-1.23.2.tgz",
        "libonnxruntime.1.23.2.dylib",
        11_676_322,
        "d10359e16347b57d9959f7e80a225a5b4a66ed7d7e007274a15cae86836485a6"
    )
} else {
    None
};

macro_rules! model {
    ($name:literal, $bytes:literal, $sha256:literal) => {
        Piece {
            name: $name,
            url: concat!(
                "https://huggingface.co/nvidia/Audio2Face-3D-v3.0/resolve/",
                "b74132732fd9a9d29b237bec193ded64c9745e91/",
                $name
            ),
            bytes: $bytes,
            sha256: $sha256,
            inside: None,
        }
    };
}

const MODEL: [Piece; 13] = [
    model!(
        "model_config_Claire.json",
        880,
        "0819530451ad28ef42c1a478398850dc91e32475a49f9899ed37216309107fb4"
    ),
    model!(
        "model_config_James.json",
        882,
        "a8f1b3a0868611e4ec22f798877ae83f7aca293194d2d039961185f788a95030"
    ),
    model!(
        "model_config_Mark.json",
        884,
        "56e2e44b1051813714ab5db70037653a4ff8d907ed45b4d72e6ab96e38ac6421"
    ),
    model!(
        "bs_skin_config_Claire.json",
        4_667,
        "e2b508c5d17f1fb01c3a5b0292072d09e66e8c55bc23fcbe0c9aee8f8eae1713"
    ),
    model!(
        "bs_skin_config_James.json",
        4_667,
        "51ff9803d97c92cadc4f1bad07331ccde3c431d301e564208f5b2071995aecf2"
    ),
    model!(
        "bs_skin_config_Mark.json",
        4_667,
        "6a074ba302866485cd6c05805f7414b117b73382b6ec95a4d50b4733809ef1b0"
    ),
    model!(
        "model_data_Claire.npz",
        972_958,
        "4f05331263fa609321335e55c20922f4d6709d33160d368c3b537f019429ea4f"
    ),
    model!(
        "model_data_James.npz",
        972_958,
        "23f653f88fceddda3ae137a7c2199a59ed36822f7f9681234eaad38ba7d753f3"
    ),
    model!(
        "model_data_Mark.npz",
        972_958,
        "8843a3a6599b263fd368ff445f4c7a9f9b4454f739271560004d1589693886cf"
    ),
    model!(
        "bs_skin_Claire.npz",
        15_297_809,
        "bcb1fde2c7384fe9ec3cf9932b0fdeeda01fe4a1e42bba3817bba14e7f1716d3"
    ),
    model!(
        "bs_skin_James.npz",
        15_297_809,
        "da119b5291de9d7b711ccd34c99f5a9cec001f5d1e25083c294d3c02f642691c"
    ),
    model!(
        "bs_skin_Mark.npz",
        15_297_809,
        "a13234c0fa07e5c3bea3b2f4ad1d5c17fcec5482285607a2c3cd79099ed81297"
    ),
    model!(
        "network.onnx",
        724_844_664,
        "db47c2701ca849de443c9e9f25657210f829a74fc458ee6fed603a8a501253a8"
    ),
];

/// All there is to fetch for this computer; nothing where it cannot run.
pub fn pieces() -> Vec<Piece> {
    match RUNTIME {
        Some(runtime) => std::iter::once(runtime).chain(MODEL).collect(),
        None => Vec::new(),
    }
}

/// Whether a voice can be made into a face on this kind of computer at all.
pub fn runs_here() -> bool {
    RUNTIME.is_some() && cfg!(not(target_os = "android"))
}

/// What of it is not in `dir`. A file that is there is whole: it is put there
/// by its last name only once it is known to be right.
pub fn missing(dir: &Path) -> Vec<Piece> {
    let there = |piece: &Piece| dir.join(piece.name).is_file();
    let mut all = pieces();
    all.retain(|piece| !there(piece));
    all
}

/// Whether all of it is in `dir`.
pub fn is_whole(dir: &Path) -> bool {
    runs_here() && missing(dir).is_empty()
}

/// Where the library is.
pub fn library(dir: &Path) -> PathBuf {
    dir.join(RUNTIME.map_or("onnxruntime", |piece| piece.name))
}

/// Takes `piece` out of the archive it came in, a zip or a `.tar.gz`.
pub fn unpack(piece: &Piece, archive: &Path, to: &Path) -> Result<(), String> {
    let inside = piece.inside.ok_or("it is no archive")?;
    let open = || std::fs::File::open(archive).map_err(|e| e.to_string());
    let bytes = if piece.url.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(open()?).map_err(|e| e.to_string())?;
        let found = {
            let mut names = zip.file_names().flatten();
            let found = names.find(|name| is_at(name, inside));
            found.map(|name| name.into_owned())
        };
        let found = found.ok_or_else(|| gone(inside))?;
        let mut bytes = Vec::new();
        let entry = zip.by_name(&found).map_err(|e| e.to_string())?;
        entry
            .take(MOST)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        bytes
    } else {
        from_tar(flate2::read::GzDecoder::new(open()?), inside)?
    };
    std::fs::write(to, bytes).map_err(|e| format!("cannot write {}: {e}", to.display()))
}

/// Larger than any library.
const MOST: u64 = 512 * 1024 * 1024;

fn gone(inside: &str) -> String {
    format!("there is no {inside} in what was fetched")
}

/// Whether a name in an archive is `inside`, in the one folder that all of
/// the archive is in.
fn is_at(name: &str, inside: &str) -> bool {
    let name = name.trim_start_matches("./");
    name.split_once('/').is_some_and(|(_, rest)| rest == inside)
}

/// A file out of a tar: blocks of 512 bytes, one that says what comes and as
/// many as that takes.
fn from_tar(mut tar: impl Read, inside: &str) -> Result<Vec<u8>, String> {
    let damaged = |e: std::io::Error| format!("a damaged archive: {e}");
    let mut head = [0u8; 512];
    loop {
        tar.read_exact(&mut head).map_err(|_| gone(inside))?;
        if head.iter().all(|b| *b == 0) {
            return Err(gone(inside));
        }
        let text = |from: usize, to: usize| {
            let field = &head[from..to];
            let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
            String::from_utf8_lossy(&field[..end]).trim().to_string()
        };
        let size = u64::from_str_radix(&text(124, 136), 8);
        let size = size.ok().filter(|size| *size < MOST);
        let size = size.ok_or("a damaged archive")?;
        let (name, kind) = (text(0, 100), head[156]);
        let blocks = size.div_ceil(512) * 512;
        if matches!(kind, 0 | b'0') && is_at(&name, inside) {
            let mut bytes = Vec::new();
            tar.take(size).read_to_end(&mut bytes).map_err(damaged)?;
            if bytes.len() as u64 != size {
                return Err("a damaged archive".into());
            }
            return Ok(bytes);
        }
        std::io::copy(&mut tar.by_ref().take(blocks), &mut std::io::sink()).map_err(damaged)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn every_piece_can_be_told_from_another() {
        for piece in pieces() {
            assert!(piece.url.starts_with("https://"), "{piece:?}");
            assert!(piece.sha256.len() == 64 && piece.bytes > 0, "{piece:?}");
        }
        let nowhere = Path::new("no/such/folder");
        assert_eq!(missing(nowhere), pieces());
        assert!(!is_whole(nowhere));
    }

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kreate-kit-{}-{name}", std::process::id()))
    }

    fn piece(url: &'static str) -> Piece {
        Piece {
            name: "x.dll",
            url,
            bytes: 1,
            sha256: "",
            inside: Some("lib/x.dll"),
        }
    }

    #[test]
    fn the_library_is_taken_out_of_a_zip() {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, what) in [("a-1/x.dll", "wrong"), ("a-1/lib/x.dll", "right")] {
            zip.start_file(name, options).unwrap();
            zip.write_all(what.as_bytes()).unwrap();
        }
        let (from, to) = (scratch("a.zip"), scratch("a.dll"));
        std::fs::write(&from, zip.finish().unwrap().into_inner()).unwrap();
        unpack(&piece("https://x/a.zip"), &from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"right");
        std::fs::remove_file(&from).unwrap();
        std::fs::remove_file(&to).unwrap();
    }

    #[test]
    fn the_library_is_taken_out_of_a_tar() {
        let mut tar: Vec<u8> = Vec::new();
        for (name, kind, what) in [
            ("./a-1/", b'5', &b""[..]),
            ("./a-1/README", b'0', &[b'r'; 700][..]),
            ("./a-1/lib/x.dll", b'2', &b""[..]),
            ("./a-1/lib/x.dll", b'0', &b"right"[..]),
        ] {
            let mut head = [0u8; 512];
            head[..name.len()].copy_from_slice(name.as_bytes());
            head[124..135].copy_from_slice(format!("{:011o}", what.len()).as_bytes());
            head[156] = kind;
            tar.extend(head);
            tar.extend(what);
            tar.resize(tar.len().div_ceil(512) * 512, 0);
        }
        tar.extend([0u8; 1024]);
        assert_eq!(from_tar(&tar[..], "lib/x.dll").unwrap(), b"right");
        assert!(from_tar(&tar[..], "lib/y.dll").is_err());
        assert!(from_tar(&tar[..700], "lib/x.dll").is_err());
        // As it comes: squeezed, in a file.
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        let (from, to) = (scratch("a.tgz"), scratch("b.dll"));
        std::fs::write(&from, gz.finish().unwrap()).unwrap();
        unpack(&piece("https://x/a.tgz"), &from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"right");
        std::fs::remove_file(&from).unwrap();
        std::fs::remove_file(&to).unwrap();
    }
}
