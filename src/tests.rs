use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "inno-data-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn put(data: &mut [u8], at: usize, value: usize) {
    data[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

fn block(out: &mut Vec<u8>, packed: &[u8]) {
    let mut header = [0; 9];
    put(&mut header, 4, packed.len() + 4);
    header[8] = 1;
    let crc = crc32fast::hash(&header[4..]);
    put(&mut header, 0, crc as usize);
    out.extend(header);
    out.extend(crc32fast::hash(packed).to_le_bytes());
    out.extend(packed);
}

// Synthetic raw LZMA streams generated with Python's lzma.compress and a 4 KiB
// dictionary. The two files contain "abc" and "DONOTWRITE", respectively.
// Header fields not required by the profile are zero.
fn fixture(modern: bool) -> Vec<u8> {
    let (payload, info, locations): (&[u8], &[u8], &[u8]) = if modern {
        (
            b"\x1c\x01\x00\x0cabcDONOTWRITE\x00",
            &[
                93, 0, 16, 0, 0, 0, 0, 111, 80, 69, 68, 52, 159, 146, 73, 156, 116, 228, 163, 182,
                67, 26, 162, 132, 185, 18, 48, 10, 64, 91, 240, 42, 23, 37, 51, 91, 53, 40, 237,
                98, 246, 208, 144, 44, 175, 129, 164, 235, 5, 179, 202, 7, 91, 156, 147, 38, 252,
                227, 255, 254, 168, 20, 0,
            ],
            &[
                93, 0, 16, 0, 0, 0, 0, 110, 0, 75, 140, 74, 3, 6, 227, 190, 204, 121, 23, 105, 211,
                176, 92, 44, 86, 215, 102, 192, 87, 159, 173, 211, 251, 3, 179, 241, 40, 252, 127,
                212, 48, 190, 25, 150, 131, 24, 99, 227, 84, 6, 122, 105, 152, 26, 6, 19, 179, 40,
                104, 116, 122, 55, 2, 199, 38, 98, 23, 163, 229, 137, 253, 229, 255, 255, 242, 132,
                128, 0,
            ],
        )
    } else {
        (
            &[
                93, 0, 16, 0, 0, 0, 48, 152, 136, 149, 149, 145, 223, 194, 36, 112, 101, 0, 168,
                235, 200, 18, 30, 255, 255, 179, 116, 0, 0,
            ],
            &[
                93, 0, 16, 0, 0, 0, 0, 111, 56, 69, 164, 52, 159, 146, 73, 156, 116, 228, 163, 182,
                67, 26, 162, 132, 185, 18, 48, 10, 64, 91, 240, 42, 23, 37, 51, 91, 44, 87, 253,
                96, 47, 180, 144, 44, 175, 129, 164, 235, 5, 179, 202, 2, 15, 76, 122, 77, 0, 87,
                255, 254, 167, 96, 0,
            ],
            &[
                93, 0, 16, 0, 0, 0, 0, 110, 0, 75, 140, 74, 49, 195, 65, 97, 67, 167, 31, 14, 149,
                252, 66, 180, 184, 86, 4, 228, 56, 76, 163, 118, 98, 138, 198, 45, 167, 125, 96,
                89, 162, 187, 78, 52, 78, 19, 182, 89, 241, 211, 49, 225, 232, 121, 205, 78, 161,
                168, 120, 175, 105, 150, 194, 255, 255, 243, 250, 0, 0,
            ],
        )
    };
    let mut out = vec![0; 64];
    out[..2].copy_from_slice(b"MZ");
    out.extend(b"zlb\x1a");
    out.extend(payload);
    if modern {
        out.extend([28, 0]);
    }
    let header = out.len();
    out.extend(if modern {
        b"Inno Setup Setup Data (5.5.7)"
    } else {
        b"Inno Setup Setup Data (5.2.1)"
    });
    out.resize(header + 64, 0);
    block(&mut out, info);
    block(&mut out, locations);
    let len = out.len();
    let record = &mut out[8..52];
    record[..12].copy_from_slice(b"rDlPtS\xcd\xe6\xd7\x7b\x0b\x2a");
    for (at, n) in [(12, 1), (16, len), (20, len), (32, header), (36, 64)] {
        put(record, at, n);
    }
    let hash = crc32fast::hash(&record[..40]);
    put(record, 40, hash as usize);
    out
}

#[test]
fn both_codecs_extract_only_data_and_respect_budget() {
    for modern in [false, true] {
        let temp = Scratch::new();
        let path = temp.0.join("package");
        let dest = temp.0.join("out");
        fs::write(&path, fixture(modern)).unwrap();
        let mut package = Package::open(&path, None).unwrap();
        assert_eq!(package.entries().len(), 2);
        assert!(package.entries()[1].output.is_none());
        assert!(package.extract(&dest, 2).is_err());
        assert!(!dest.exists());
        assert_eq!(package.extract(&dest, 3).unwrap(), 3);
        assert_eq!(fs::read(dest.join("app/mod/demo.lvl")).unwrap(), b"abc");
        assert!(!dest.join("app/never.exe").exists());
        assert!(package.extract(&dest, 3).is_err());
        assert!(dest.join("app/mod/demo.lvl").exists());
    }
}

#[test]
fn cancellation_leaves_no_partial_files_and_allows_retry() {
    let temp = Scratch::new();
    let path = temp.0.join("package");
    let dest = temp.0.join("out");
    fs::write(&path, fixture(true)).unwrap();
    let mut package = Package::open(&path, None).unwrap();
    let mut calls = vec![];
    let result = package.extract_with_progress(&dest, 3, |written, total| {
        calls.push((written, total));
        if written > 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert_eq!(calls, [(0, 3), (3, 3)]);
    assert!(!dest.exists());
    assert_eq!(package.extract(&dest, 3).unwrap(), 3);
}

#[test]
fn corrupt_headers_and_payloads_fail_closed() {
    let temp = Scratch::new();
    let path = temp.0.join("package");
    let dest = temp.0.join("out");
    let bytes = fixture(true);
    for at in [48, 160, bytes.len() - 1] {
        let mut bad = bytes.clone();
        bad[at] ^= 1;
        fs::write(&path, &bad).unwrap();
        assert!(Package::open(&path, None).is_err());
    }
    let mut bad = bytes;
    bad[72] ^= 1;
    fs::write(&path, bad).unwrap();
    let mut package = Package::open(&path, None).unwrap();
    assert!(package.extract(&dest, 3).is_err());
    assert!(!dest.exists());
}

fn zip(payload: &[u8], deflated: bool) -> Vec<u8> {
    let packed = if deflated {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(payload).unwrap();
        encoder.finish().unwrap()
    } else {
        payload.to_vec()
    };
    let mut buf = vec![0; 30];
    buf[..4].copy_from_slice(b"PK\x03\x04");
    buf[8] = if deflated { 8 } else { 0 };
    put(&mut buf, 14, crc32fast::hash(payload) as usize);
    put(&mut buf, 18, packed.len());
    put(&mut buf, 22, payload.len());
    buf[26] = 5;
    buf.extend(b"a.exe");
    buf.extend(packed);
    let start = buf.len();
    let mut cd = [0; 46];
    cd[..4].copy_from_slice(b"PK\x01\x02");
    cd[8..30].copy_from_slice(&buf[6..28]);
    buf.extend(cd);
    buf.extend(b"a.exe");
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8] = 1;
    end[10] = 1;
    put(&mut end, 12, 51);
    put(&mut end, 16, start);
    buf.extend(end);
    buf
}

#[test]
fn exact_zip_selection_and_container_crc() {
    for deflated in [false, true] {
        let temp = Scratch::new();
        let path = temp.0.join("archive");
        let mut bytes = zip(&fixture(false), deflated);
        fs::write(&path, &bytes).unwrap();
        assert!(Package::open(&path, Some("other.exe")).is_err());
        let mut package = Package::open(&path, Some("a.exe")).unwrap();
        package.extract(temp.0.join("out"), 3).unwrap();
        let central = bytes.len() - 22 - 51;
        bytes[14] ^= 1;
        bytes[central + 16] ^= 1;
        fs::write(&path, bytes).unwrap();
        let bad = Package::open(&path, Some("a.exe"));
        if deflated {
            assert!(bad.is_err());
        } else {
            assert!(bad.unwrap().extract(temp.0.join("bad"), 3).is_err());
        }
    }
}

mod randomized;
