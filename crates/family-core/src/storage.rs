use crate::{hex_id, object_path, Asset};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path},
};
use tempfile::NamedTempFile;

pub fn sync_dir(p: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(p)?.sync_all()?;
    Ok(())
}

pub fn input(root: &Path, relative: &str) -> Result<File> {
    let rel = Path::new(relative);
    ensure!(
        !rel.is_absolute() && !relative.contains(['\\', '\0']) && !relative.is_empty(),
        "invalid relative path"
    );
    #[cfg(unix)]
    let mut file = File::open(root)?;
    #[cfg(not(unix))]
    let mut path = root.to_owned();
    let mut parts = rel.components().peekable();
    while let Some(c) = parts.next() {
        let Component::Normal(name) = c else {
            anyhow::bail!("invalid path component")
        };
        #[cfg(unix)]
        {
            use rustix::fs::{openat, Mode, OFlags};
            let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
            if parts.peek().is_some() {
                flags |= OFlags::DIRECTORY;
            }
            file = File::from(openat(&file, name, flags, Mode::empty())?);
        }
        #[cfg(not(unix))]
        {
            path.push(name);
            ensure!(!path.is_symlink(), "symlink");
        }
    }
    #[cfg(not(unix))]
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "expected a regular file");
    Ok(file)
}

fn mime(sig: &[u8], kind: &str) -> Result<&'static str> {
    let result = if sig.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if sig.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if sig.starts_with(b"GIF8") {
        "image/gif"
    } else if sig.starts_with(b"II*\0") || sig.starts_with(b"MM\0*") {
        "image/tiff"
    } else if sig.starts_with(b"RIFF") {
        match sig.get(8..12) {
            Some(b"WEBP") => "image/webp",
            Some(b"WAVE") => "audio/wav",
            Some(b"AVI ") => "video/x-msvideo",
            _ => "application/octet-stream",
        }
    } else if sig.get(4..8) == Some(b"ftyp") {
        match sig.get(8..12) {
            Some(b"heic" | b"heix" | b"mif1" | b"msf1" | b"hevc" | b"hevx") if kind == "photo" => {
                "image/heif"
            }
            Some(b"avif" | b"avis") => "image/avif",
            Some(b"qt  ") => "video/quicktime",
            _ if kind == "audio" => "audio/mp4",
            _ => "video/mp4",
        }
    } else if sig.starts_with(b"ID3") || (sig.len() > 1 && sig[0] == 0xff && sig[1] & 0xe0 == 0xe0)
    {
        if sig.len() > 1 && sig[0] == 0xff && sig[1] & 0xf6 == 0xf0 {
            "audio/aac"
        } else {
            "audio/mpeg"
        }
    } else if sig.starts_with(b"OggS") {
        "audio/ogg"
    } else if sig.starts_with(b"fLaC") {
        "audio/flac"
    } else if sig.starts_with(b"#!AMR") {
        "audio/amr"
    } else if sig.starts_with(b"\x1a\x45\xdf\xa3") {
        "video/x-matroska"
    } else {
        "application/octet-stream"
    };
    ensure!(
        result.starts_with(match kind {
            "photo" => "image/",
            "video" => "video/",
            "audio" => "audio/",
            _ => anyhow::bail!("unknown media kind"),
        }) || result == "application/octet-stream",
        "media header does not match expected kind"
    );
    Ok(result)
}

fn transfer(mut source: File, mut destination: impl Write, a: &Asset) -> Result<&'static str> {
    ensure!(
        a.bytes > 0
            && a.bytes <= i64::MAX as u64
            && source.metadata()?.len() == a.bytes
            && hex_id(&a.sha256, 64),
        "invalid file size or checksum"
    );
    let mut buf = vec![0; 256 * 1024];
    let mut total = 0u64;
    let mut hash = Sha256::new();
    let mut header = Vec::with_capacity(64);
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= a.bytes, "source changed");
        header.extend_from_slice(&buf[..n.min(64 - header.len())]);
        hash.update(&buf[..n]);
        destination.write_all(&buf[..n])?;
    }
    ensure!(
        total == a.bytes && format!("{:x}", hash.finalize()) == a.sha256,
        "SHA-256 mismatch"
    );
    mime(&header, &a.kind)
}

pub fn verify(file: File, a: &Asset) -> Result<&'static str> {
    transfer(file, std::io::sink(), a)
}

/// The same digest in another collection gets a separate object and access scope.
pub fn ingest(
    root: &Path,
    collection: &str,
    from: &Path,
    a: &Asset,
) -> Result<(&'static str, bool)> {
    let dest = object_path(root, collection, &a.sha256)?;
    let folder = dest.parent().context("object folder")?;
    if dest.exists() {
        return Ok((verify(File::open(dest)?, a)?, false));
    }
    let source = input(from, &a.path)?;
    fs::create_dir_all(folder)?;
    let mut tmp = NamedTempFile::new_in(folder)?;
    let detected = transfer(source, tmp.as_file_mut(), a)?;
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(&dest) {
        Ok(_) => {
            sync_dir(folder)?;
            sync_dir(folder.parent().unwrap())?;
            sync_dir(&root.join("media/objects"))?;
            Ok((detected, true))
        }
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok((verify(File::open(dest)?, a)?, false))
        }
        Err(e) => Err(e.error.into()),
    }
}

pub fn export_copy(root: &Path, collection: &str, a: &Asset, output: &Path) -> Result<()> {
    let mut f = File::create_new(output)?;
    transfer(
        File::open(object_path(root, collection, &a.sha256)?)?,
        &mut f,
        a,
    )?;
    f.sync_all()?;
    Ok(())
}
