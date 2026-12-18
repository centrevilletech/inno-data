//! Repeatable round trips of well-formed synthetic packages.
//! The default 24 cases visit every profile and transport twice. For a longer run use
//! `INNO_DATA_RANDOM_CASES=10000 cargo test --locked randomized::package_round_trips`.
//! Case numbers are zero-based. Increasing the count leaves the earlier cases unchanged.
use super::*;

const SEED: u64 = 0x1834_aa6f_25de_7021;

struct Generator(u64);

impl Generator {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 32) as usize % limit
    }

    fn bytes(&mut self, count: usize) -> Vec<u8> {
        (0..count).map(|_| self.below(256) as u8).collect()
    }
}

// As in fixture(), synthetic raw LZMA with a 4 KiB dictionary. The seven-field
// table starts with a skipped file, then a mixed-case data name with two fields.
// The eight-field table has two case variants, including a value in slot seven.
// Only the file table changes, so both use fixture(false)'s solid bytes and locations.
const SEVEN_FIELDS: &[u8] = &[
    93, 0, 16, 0, 0, 0, 0, 111, 56, 69, 164, 52, 159, 146, 178, 173, 84, 219, 110, 152, 55, 121,
    41, 96, 102, 191, 239, 225, 255, 92, 92, 214, 25, 31, 188, 246, 83, 76, 84, 50, 7, 121, 71,
    143, 242, 64, 196, 67, 2, 31, 149, 139, 161, 33, 194, 217, 11, 65, 132, 131, 138, 238, 115,
    213, 80, 12, 222, 25, 68, 90, 98, 228, 0, 225, 192, 195, 111, 39, 124, 215, 159, 215, 141, 244,
    160, 15, 52, 150, 41, 217, 73, 105, 36, 191, 255, 242, 192, 26, 128,
];
const EIGHT_FIELDS: &[u8] = &[
    93, 0, 16, 0, 0, 0, 0, 111, 56, 69, 164, 52, 159, 146, 143, 167, 84, 69, 31, 44, 111, 222, 155,
    4, 150, 167, 156, 193, 81, 191, 56, 8, 219, 187, 218, 156, 106, 97, 155, 192, 125, 67, 73, 185,
    197, 240, 58, 7, 185, 220, 248, 182, 58, 221, 192, 184, 212, 214, 1, 152, 123, 1, 38, 4, 61,
    242, 56, 236, 28, 227, 181, 109, 76, 26, 95, 253, 75, 88, 0,
];

fn installer(rng: &mut Generator, version: &str) -> Vec<u8> {
    let modern = version == "5.5.7";
    let template = fixture(modern);
    let old_header = le32(&template, 8 + 32) as usize;
    let loader = 2 + rng.below(4096);
    let data = loader + 44 + rng.below(512);
    let mut out = rng.bytes(data);
    out[..2].copy_from_slice(b"MZ");
    out.extend_from_slice(&template[64..old_header]);
    if !modern {
        // The short LZMA stream also fits larger decoder dictionaries.
        put(&mut out, data + 5, 4096 << rng.below(5));
    }
    let header = out.len();
    out.extend_from_slice(format!("Inno Setup Setup Data ({version})").as_bytes());
    out.resize(header + 64, 0);
    let info = old_header + 64;
    let locations = info + 9 + le32(&template, info + 4) as usize;
    match version {
        "5.2.3" => block(&mut out, SEVEN_FIELDS),
        "5.3.6" => block(&mut out, EIGHT_FIELDS),
        _ => out.extend_from_slice(&template[info..locations]),
    }
    out.extend_from_slice(&template[locations..]);
    let len = out.len();
    let record = &mut out[loader..loader + 44];
    record.copy_from_slice(&template[8..52]);
    for (at, value) in [(16, len), (20, len), (32, header), (36, data)] {
        put(record, at, value);
    }
    let crc = crc32fast::hash(&record[..40]);
    put(record, 40, crc as usize);
    out
}

// A ZIP32 directory with several identically named files in different folders.
// Give each local record its own extra field and each directory record a comment.
fn archive(rng: &mut Generator, payload: &[u8], deflated: bool) -> (Vec<u8>, String) {
    let count = 2 + rng.below(5);
    let selected = rng.below(count);
    let prefix = format!("Collection {}/Édition", rng.below(10000));
    let name = |i| format!("{prefix}/{i}/Setup.exe");
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for i in 0..count {
        let member = name(i);
        let filler_len = rng.below(512);
        let filler = rng.bytes(filler_len);
        let data = if i == selected { payload } else { &filler };
        let compress = if i == selected {
            deflated
        } else {
            rng.below(2) == 1
        };
        let packed = if compress {
            let level = flate2::Compression::new(1 + rng.below(9) as u32);
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), level);
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap()
        } else {
            data.to_vec()
        };
        let extra = rng.below(32);
        let offset = out.len();
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        local[4] = 20;
        local[7] = 8; // UTF-8
        local[8] = if compress { 8 } else { 0 };
        local[12] = 33; // 1980-01-01
        put(&mut local, 14, crc32fast::hash(data) as usize);
        put(&mut local, 18, packed.len());
        put(&mut local, 22, data.len());
        local[26] = member.len() as u8;
        local[28] = (4 + extra) as u8;
        out.extend(local);
        out.extend_from_slice(member.as_bytes());
        out.extend([0xfe, 0xca, extra as u8, 0]);
        out.extend(rng.bytes(extra));
        out.extend(packed);
        let mut central = [0; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        central[4] = 20;
        central[6..30].copy_from_slice(&local[4..28]);
        let comment = rng.below(32);
        central[32] = comment as u8;
        put(&mut central, 42, offset);
        directory.extend(central);
        directory.extend_from_slice(member.as_bytes());
        directory.extend(vec![b'x'; comment]);
    }
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8] = count as u8;
    end[10] = count as u8;
    put(&mut end, 12, directory.len());
    put(&mut end, 16, out.len());
    out.extend(directory);
    out.extend(end);
    (out, name(selected))
}

#[test]
fn package_round_trips() {
    let cases = std::env::var("INNO_DATA_RANDOM_CASES")
        .map(|s| {
            s.parse::<usize>()
                .expect("INNO_DATA_RANDOM_CASES must be a positive integer")
        })
        .unwrap_or(24);
    assert!(cases > 0);
    for case in 0..cases {
        let mut rng = Generator(SEED ^ case as u64);
        let version = ["5.2.1", "5.2.3", "5.3.6", "5.5.7"][case % 4];
        let raw = installer(&mut rng, version);
        let transport = (case / 4) % 3;
        let (bytes, member) = if transport == 0 {
            (raw, None)
        } else {
            let (bytes, name) = archive(&mut rng, &raw, transport == 2);
            (bytes, Some(name))
        };
        let scratch = Scratch::new();
        let path = scratch.0.join("input");
        let out = scratch.0.join("result");
        fs::write(&path, bytes).unwrap();
        let mut package = Package::open(&path, member.as_deref()).unwrap_or_else(|err| {
            panic!("case {case}, version {version}, transport {transport}: {err}")
        });
        assert_eq!(package.version(), version, "case {case}");
        let (paths, outputs, fields) = match version {
            "5.2.3" => (
                ["tmp/stage/cache.dat", "app/Pack One/AddME.sCript"],
                [None, Some("app/Pack One/AddME.sCript")],
                [vec![], vec![(1, "Core"), (6, "install")]],
            ),
            "5.3.6" => (
                ["app/Maps/Omega.LVL", "app/maps/omega.lvl"],
                [
                    Some("variants/0000/app/Maps/Omega.LVL"),
                    Some("variants/0001/app/maps/omega.lvl"),
                ],
                [vec![(0, "blue")], vec![(7, "green")]],
            ),
            _ => (
                ["app/mod/demo.lvl", "app/never.exe"],
                [Some("app/mod/demo.lvl"), None],
                [vec![], vec![]],
            ),
        };
        let contents: [&[u8]; 2] = [b"abc", b"DONOTWRITE"];
        let mut budget = 0;
        assert_eq!(package.entries().len(), 2, "case {case}");
        for (i, entry) in package.entries().iter().enumerate() {
            assert_eq!(entry.index, i, "case {case}");
            assert_eq!(entry.path, Path::new(paths[i]), "case {case}");
            assert_eq!(
                entry.output.as_deref(),
                outputs[i].map(Path::new),
                "case {case}"
            );
            assert_eq!(entry.size, contents[i].len() as u64, "case {case}");
            let actual: Vec<_> = entry.fields.iter().map(|(i, s)| (*i, s.as_str())).collect();
            assert_eq!(actual, fields[i], "case {case}");
            if outputs[i].is_some() {
                budget += contents[i].len() as u64;
            }
        }
        let written = package
            .extract(&out, budget + rng.below(8) as u64)
            .unwrap_or_else(|err| {
                panic!("case {case}, version {version}, transport {transport}: {err}")
            });
        assert_eq!(written, budget, "case {case}");
        for (i, dest) in outputs.into_iter().enumerate() {
            if let Some(dest) = dest {
                assert_eq!(
                    fs::read(out.join(dest)).unwrap(),
                    contents[i],
                    "case {case}"
                );
            }
            if dest != Some(paths[i]) {
                assert!(!out.join(paths[i]).exists(), "case {case}");
            }
        }
    }
}
