use anyhow::Result;
use chrono::{DateTime, NaiveDateTime};
use exif::{In, Tag};
use family_core::{storage, Asset};
use serde_json::json;
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

fn exif_clock(f: File) -> Option<(String, String)> {
    let exif = exif::Reader::new()
        .read_from_container(&mut BufReader::new(f))
        .ok()?;
    let text = |tag| match &exif.get_field(tag, In::PRIMARY)?.value {
        exif::Value::Ascii(parts) => {
            Some(std::str::from_utf8(parts.first()?).ok()?.trim().to_owned())
        }
        _ => None,
    };
    let original = text(Tag::DateTimeOriginal)?;
    let dt = NaiveDateTime::parse_from_str(&original, "%Y:%m:%d %H:%M:%S").ok()?;
    let mut timestamp = dt.format("%Y-%m-%dT%H:%M:%S").to_string();
    if let Some(fraction) = text(Tag::SubSecTimeOriginal)
        .filter(|x| !x.is_empty() && x.len() <= 9 && x.bytes().all(|c| c.is_ascii_digit()))
    {
        timestamp.push('.');
        timestamp.push_str(&fraction);
    }
    if let Some(zone) = text(Tag::OffsetTimeOriginal) {
        let full = format!("{timestamp}{zone}");
        if DateTime::parse_from_rfc3339(&full).is_ok() {
            timestamp = full;
        }
    }
    Some((timestamp, original))
}

// Only read the movie header. A container creation date can be the time of an edit.
fn atom(f: &mut File, mut at: u64, end: u64, name: &[u8; 4]) -> Option<(u64, u64)> {
    let mut buf = [0u8; 8];
    for _ in 0..4096 {
        if at.checked_add(8)? > end {
            return None;
        }
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut buf).ok()?;
        let found = &buf[4..] == name;
        let (header, size) = match u32::from_be_bytes(buf[..4].try_into().ok()?) {
            0 => (8, end - at),
            1 => {
                f.read_exact(&mut buf).ok()?;
                (16, u64::from_be_bytes(buf))
            }
            x => (8, x as u64),
        };
        let next = at.checked_add(size)?;
        if size < header || next > end {
            return None;
        }
        if found {
            return Some((at + header, next));
        }
        at = next;
    }
    None
}

fn movie_clock(mut f: File) -> Option<i64> {
    let len = f.metadata().ok()?.len();
    let (start, end) = atom(&mut f, 0, len, b"moov")?;
    let (start, end) = atom(&mut f, start, end, b"mvhd")?;
    if end - start < 8 {
        return None;
    }
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut b = [0u8; 8];
    f.read_exact(&mut b).ok()?;
    let mac_time = match b[0] {
        0 => u32::from_be_bytes(b[4..].try_into().ok()?) as i64,
        1 if end - start >= 12 => {
            f.seek(SeekFrom::Start(start + 4)).ok()?;
            f.read_exact(&mut b).ok()?;
            i64::try_from(u64::from_be_bytes(b)).ok()?
        }
        _ => return None,
    };
    (mac_time > 0).then_some(mac_time - 2_082_844_800)
}

pub fn enrich(input: &Path, a: &mut Asset) -> Result<()> {
    let f = storage::input(input, &a.path)?;
    if a.metadata.is_null() {
        a.metadata = json!({});
    }
    if !a.metadata.is_object() {
        return Ok(());
    }
    if a.kind == "photo" {
        if let Some((time, original)) = exif_clock(f) {
            a.metadata["exif_datetime_original"] = json!(original);
            a.metadata["exif_capture"] = json!(time);
            if a.captured_at.is_none() {
                a.captured_at = Some(time);
                a.metadata["capture_origin"] = json!("exif");
            }
        }
    } else if let Some(seconds) = movie_clock(f) {
        a.metadata["container_created_utc_s"] = json!(seconds);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn iso_versions_and_bad_atom_bounds() {
        for v in [0, 1] {
            let mut file = tempfile::tempfile().unwrap();
            let time = 3_818_505_600u64.to_be_bytes();
            let size = if v == 0 { 24u32 } else { 28 };
            for part in [
                &size.to_be_bytes()[..],
                b"moov",
                &(size - 8).to_be_bytes(),
                b"mvhd",
                &[v, 0, 0, 0],
                &time[if v == 0 { 4 } else { 0 }..],
            ] {
                file.write_all(part).unwrap();
            }
            assert_eq!(movie_clock(file.try_clone().unwrap()), Some(1735660800));
            file.set_len(22).unwrap();
            assert_eq!(movie_clock(file), None);
        }
    }
}
