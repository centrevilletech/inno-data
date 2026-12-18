//! Layout inferred from length fields, checksums and repeated record boundaries.
use crate::{check, invalid, le32, Entry, Package, Source, MAX_FILE, MAX_TOTAL};
use lzma_rust2::{Lzma2Reader, LzmaReader};
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::PathBuf;

const LOADER: &[u8] = b"rDlPtS\xcd\xe6\xd7\x7b\x0b\x2a";
const MAX_METADATA: usize = 4 << 20;
const MAX_ENTRIES: usize = 4096;

pub(super) fn decoder<'a>(
    mut input: impl Read + 'a,
    second: bool,
) -> io::Result<Box<dyn Read + 'a>> {
    let mut prop = [0];
    input.read_exact(&mut prop)?;
    if second {
        check(prop[0] == 28, "unsupported LZMA2 dictionary")?;
        Ok(Box::new(Lzma2Reader::new(input, 64 << 20, None)))
    } else {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        let dictionary = u32::from_le_bytes(bytes);
        check(
            prop[0] == 0x5d && (4096..=64 << 20).contains(&dictionary),
            "unsupported LZMA properties",
        )?;
        Ok(Box::new(LzmaReader::new_with_props(
            input,
            u64::MAX,
            prop[0],
            dictionary,
            None,
        )?))
    }
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    let (head, rest) = data
        .split_at_checked(len)
        .ok_or_else(|| invalid("truncated record"))?;
    *data = rest;
    Ok(head)
}

fn string<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let n = le32(take(data, 4)?, 0);
    take(data, n as usize)
}

fn block(data: &mut &[u8]) -> io::Result<Vec<u8>> {
    let header = take(data, 9)?;
    check(
        header[8] == 1 && le32(header, 0) == crc32fast::hash(&header[4..]),
        "bad compressed header or CRC",
    )?;
    let raw = take(data, le32(header, 4) as usize)?;
    let mut packed = Vec::with_capacity(raw.len());
    for part in raw.chunks(4100) {
        check(
            part.len() > 4 && le32(part, 0) == crc32fast::hash(&part[4..]),
            "bad block CRC",
        )?;
        packed.extend_from_slice(&part[4..]);
    }
    let mut out = Vec::new();
    decoder(&packed[..], false)?
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut out)?;
    check(out.len() <= MAX_METADATA, "metadata exceeds limit")?;
    Ok(out)
}

pub(super) fn parse(mut source: Source) -> io::Result<Package> {
    let stub = source.bytes(0, source.len.min(512 << 10) as usize)?;
    check(
        stub.starts_with(b"MZ"),
        "expected installer (for ZIP specify member)",
    )?;
    let mut loaders = stub.windows(44).filter(|r| {
        r.starts_with(LOADER) && le32(r, 12) == 1 && le32(r, 40) == crc32fast::hash(&r[..40])
    });
    let record = loaders
        .next()
        .ok_or_else(|| invalid("no supported loader with valid CRC"))?;
    check(loaders.next().is_none(), "ambiguous loader")?;
    let end = u64::from(le32(record, 20));
    let header = u64::from(le32(record, 32));
    let data = u64::from(le32(record, 36));
    check(
        u64::from(le32(record, 16)) == source.len
            && end <= source.len
            && header < end
            && end - header <= MAX_METADATA as u64
            && data + 4 < header,
        "invalid loader offsets",
    )?;
    let raw = source.bytes(header, (end - header) as usize)?;
    let mut metadata = &raw[..];
    let tag = take(&mut metadata, 64)?;
    let version = ["5.2.1", "5.2.3", "5.3.6", "5.5.7"]
        .into_iter()
        .find(|v| {
            let label = format!("Inno Setup Setup Data ({v})");
            tag.starts_with(label.as_bytes()) && tag[label.len()..].iter().all(|b| *b == 0)
        })
        .ok_or_else(|| invalid("unsupported Inno version or encoding"))?;
    let info = block(&mut metadata)?;
    let locations = block(&mut metadata)?;
    check(metadata.is_empty(), "unexpected metadata trailer")?;
    let start = data + 4;
    check(source.bytes(data, 4)? == b"zlb\x1a", "missing solid chunk")?;
    let (entries, packed) = tables(&info, &locations, version)?;
    let tail = if version == "5.5.7" { 2 } else { 0 };
    check(
        packed <= header - start && header - start - packed == tail,
        "solid extent mismatch",
    )?;
    if tail != 0 {
        check(
            source.bytes(start + packed, 2)? == [28, 0],
            "unexpected LZMA2 trailer",
        )?;
    }
    Ok(Package {
        source,
        version,
        entries,
        start,
        packed,
    })
}

fn u64_at(row: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(row[offset..offset + 8].try_into().unwrap())
}

fn tables(mut info: &[u8], locations: &[u8], version: &str) -> io::Result<(Vec<Entry>, u64)> {
    let modern = version == "5.5.7";
    let width = if modern { 74 } else { 70 };
    let count = locations.len() / width;
    check(
        (1..=MAX_ENTRIES).contains(&count) && locations.len() % width == 0,
        "invalid location table size",
    )?;
    for _ in 0..if modern { 32 } else { 29 } {
        string(&mut info)?;
    }
    let prefix = take(&mut info, 64)?;
    let fixed = take(&mut info, 96)?;
    check(
        le32(prefix, 60) as usize == count && le32(fixed, 0) as usize == count,
        "file and location counts disagree",
    )?;
    // Limit the profile to the observed empty password/hash and salt area.
    check(
        fixed[63..].iter().all(|b| *b == 0),
        "protected or unsupported setup",
    )?;
    let mut entries = file_table(info, count, if version.starts_with("5.2.") { 7 } else { 8 })?;
    let mut total = 0;
    let packed = u64_at(locations, 28);
    let mut duplicates = HashMap::new();
    for (entry, row) in entries.iter_mut().zip(locations.chunks_exact(width)) {
        let flags = row[width - 2];
        check(
            row[..12] == [0; 12]
                && u64_at(row, 12) == total
                && u64_at(row, 28) == packed
                && row[width - 1] == 0
                && matches!(flags, 0x80 | 0x82 | 0x90),
            "unsupported split, protected or non-contiguous data",
        )?;
        entry.size = u64_at(row, 20);
        check(
            entry.size <= MAX_FILE && entry.size <= MAX_TOTAL - total,
            "payload exceeds limit",
        )?;
        total += entry.size;
        entry.digest = row[36..width - 18].to_vec();
        if flags == 0x90 {
            entry.output = None;
        }
        *duplicates
            .entry(entry.path.as_os_str().to_ascii_lowercase())
            .or_insert(0usize) += 1;
    }
    for entry in &mut entries {
        if duplicates[&entry.path.as_os_str().to_ascii_lowercase()] > 1 {
            entry.output = entry
                .output
                .as_ref()
                .map(|p| PathBuf::from(format!("variants/{:04}", entry.index)).join(p));
        }
    }
    Ok((entries, packed))
}

// Skip opaque localized messages, icons, scripts and directory declarations.
// Require one complete run of records with every location index in order.
// Bound speculative reads independently of the number of matching strings.
fn file_table(data: &[u8], count: usize, fields: usize) -> io::Result<Vec<Entry>> {
    let mut result = None;
    let mut attempts = 0;
    let mut work = 16 << 20;
    for (pos, word) in data.windows(6).enumerate() {
        if pos < 8
            || !(word == b"{app}\\" || word == b"{tmp}\\")
            || data[pos - 8..pos - 4] != [0; 4]
        {
            continue;
        }
        attempts += 1;
        check(
            attempts <= MAX_ENTRIES + 128,
            "too many file table candidates",
        )?;
        let mut cursor = &data[pos - 8..];
        let mut rows = Vec::new();
        for index in 0..count {
            let before = cursor.len();
            let row = parse_file(&mut cursor, fields, index);
            let used = before - cursor.len();
            check(used <= work, "file table scan exceeds limit")?;
            work -= used;
            let Ok(entry) = row else { break };
            rows.push(entry);
        }
        if rows.len() == count {
            check(result.is_none(), "ambiguous file table")?;
            result = Some(rows);
        }
    }
    result.ok_or_else(|| invalid("no complete supported file table"))
}

fn parse_file(data: &mut &[u8], field_count: usize, index: usize) -> io::Result<Entry> {
    check(string(data)?.is_empty(), "external source")?;
    let name = string(data)?;
    check(name.len() <= 512, "name too long")?;
    let mut fields = vec![];
    for i in 0..field_count {
        let value = string(data)?;
        check(
            value.len() <= 512 && value.iter().all(|b| (32..=126).contains(b)),
            "unsupported field",
        )?;
        if !value.is_empty() {
            fields.push((i, String::from_utf8_lossy(value).into_owned()));
        }
    }
    let tail = take(data, 43)?;
    check(
        le32(tail, 20) as usize == index && tail[42] == 0,
        "unexpected file index or type",
    )?;
    let path = relative_path(name)?;
    let file = path.file_name().unwrap().to_ascii_lowercase();
    let allowed = file == "addme.script"
        || matches!(
            path.extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("lvl" | "mvs" | "txt" | "req" | "lvl_old" | "retail" | "3patch")
        );
    Ok(Entry {
        index,
        size: 0,
        output: allowed.then(|| path.clone()),
        path,
        fields,
        digest: vec![],
    })
}

fn relative_path(name: &[u8]) -> io::Result<PathBuf> {
    let name = std::str::from_utf8(name).map_err(|_| invalid("invalid filename"))?;
    let (scope, rest) = name
        .split_once('\\')
        .ok_or_else(|| invalid("missing destination"))?;
    let mut path = match scope {
        "{app}" => PathBuf::from("app"),
        "{tmp}" => PathBuf::from("tmp"),
        _ => return Err(invalid("unsupported destination")),
    };
    // One observed profile redundantly separates the app constant and GameData.
    let rest = rest.strip_prefix('\\').unwrap_or(rest);
    for (depth, part) in rest.split('\\').enumerate() {
        check(
            depth < 24
                && !part.is_empty()
                && part.len() <= 180
                && !part.starts_with(' ')
                && !part.ends_with([' ', '.'])
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-'()".contains(&b)),
            "unsafe destination",
        )?;
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit());
        check(!device, "reserved destination")?;
        path.push(part);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_relative_and_device_free() {
        for path in [
            r"{app}\..\outside.lvl",
            r"{app}\C:\bad.lvl",
            r"{app}\nul.txt",
            r"{app}\dir.\file.txt",
            r"{tmp}\AUX .txt",
            r"{app}\dir/file.txt",
            r"{app}\x:stream.txt",
            r"{app}\foo\\bar",
            r"{user}\file.txt",
            r"{app}\COM1.txt",
            r"{app}\.",
            r"{app}\LPT9",
            "{app}\\x\0.lvl",
        ] {
            assert!(relative_path(path.as_bytes()).is_err(), "{path}");
        }
        assert_eq!(
            relative_path(br"{app}\\GameData\ok.lvl").unwrap(),
            PathBuf::from("app/GameData/ok.lvl")
        );
    }

    #[test]
    fn duplicate_destinations_are_independent_and_limits_are_checked() {
        let mut info = vec![0; 4 * 29 + 64 + 96];
        info[4 * 29 + 60] = 2;
        info[4 * 29 + 64] = 2;
        for i in 0..2 {
            let name = br"{app}\x.lvl";
            info.extend(0u32.to_le_bytes());
            info.extend((name.len() as u32).to_le_bytes());
            info.extend(name);
            info.extend([0; 7 * 4 + 20]);
            info.extend((i as u32).to_le_bytes());
            info.extend([0; 19]);
        }
        let mut locations = [0; 140];
        locations[68] = 128;
        locations[138] = 128;
        let parse = |info: &[u8], rows: &[u8]| tables(info, rows, "5.2.1");
        let (entries, _) = parse(&info, &locations).unwrap();
        assert_ne!(entries[0].output, entries[1].output);
        assert_eq!(
            entries[0].output.as_deref(),
            Some(std::path::Path::new("variants/0000/app/x.lvl"))
        );
        info[4 * 29 + 64 + 68] = 1;
        assert!(parse(&info, &locations).is_err());
        info[4 * 29 + 64 + 68] = 0;
        locations[138] = 255;
        assert!(parse(&info, &locations).is_err());
        locations[138] = 128;
        locations[90..98].copy_from_slice(&(MAX_FILE + 1).to_le_bytes());
        assert!(parse(&info, &locations).is_err());
        assert!(parse(&info, &locations[..139]).is_err());
    }

    #[test]
    fn oversized_dictionary_and_short_records_fail() {
        assert!(decoder(&[93, 255, 255, 255, 255][..], false).is_err());
        assert!(decoder(&[40][..], true).is_err());
        assert!(string(&mut &[255, 255, 255, 255][..]).is_err());
    }
}
