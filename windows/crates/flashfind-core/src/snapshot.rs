//! Fast compact binary snapshot (`index.ffdb`) so FlashFind cold-starts
//! in <150ms even before NTFS/USN incremental catch-up completes.

use crate::index::{CompactIndex, FileEntry};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"FFIDX001";

pub fn save_snapshot(index: &CompactIndex, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("ffdb.tmp");
    {
        let file = File::create(&tmp)?;
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        w.write_all(MAGIC)?;

        // Volumes
        w.write_all(&(index.volumes.len() as u32).to_le_bytes())?;
        for vol in &index.volumes {
            let b = vol.as_bytes();
            w.write_all(&(b.len() as u32).to_le_bytes())?;
            w.write_all(b)?;
        }

        // Entries (raw 20-byte POD records written cleanly in LE fields)
        w.write_all(&(index.entries.len() as u32).to_le_bytes())?;
        for e in &index.entries {
            let mut buf = [0u8; 20];
            buf[0..4].copy_from_slice(&e.parent_idx.to_le_bytes());
            buf[4..8].copy_from_slice(&e.name_offset.to_le_bytes());
            buf[8..12].copy_from_slice(&e.modified_secs.to_le_bytes());
            buf[12..16].copy_from_slice(&e.size_lo.to_le_bytes());
            buf[16..18].copy_from_slice(&e.name_len.to_le_bytes());
            buf[18..20].copy_from_slice(&e.flags.to_le_bytes());
            w.write_all(&buf)?;
        }

        // Name arena
        w.write_all(&(index.names.len() as u64).to_le_bytes())?;
        w.write_all(&index.names)?;

        // Large sizes (>4GB)
        w.write_all(&(index.large_sizes.len() as u32).to_le_bytes())?;
        for (&idx, &sz) in &index.large_sizes {
            w.write_all(&idx.to_le_bytes())?;
            w.write_all(&sz.to_le_bytes())?;
        }
        w.flush()?;
    }
    let _ = std::fs::remove_file(path);
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn load_snapshot(path: &Path) -> io::Result<CompactIndex> {
    let file = File::open(path)?;
    let mut r = BufReader::with_capacity(256 * 1024, file);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid snapshot magic"));
    }

    let vol_count = read_u32(&mut r)? as usize;
    if vol_count > 64 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too many volumes"));
    }
    let mut volumes = Vec::with_capacity(vol_count);
    for _ in 0..vol_count {
        let len = read_u32(&mut r)? as usize;
        let mut buf = vec![0u8; len];
        r.read_exact(&mut buf)?;
        volumes.push(String::from_utf8_lossy(&buf).into_owned());
    }

    let entry_count = read_u32(&mut r)? as usize;
    let mut entries = Vec::with_capacity(entry_count);
    let mut raw = [0u8; 20];
    let mut active = 0usize;
    for _ in 0..entry_count {
        r.read_exact(&mut raw)?;
        let e = FileEntry {
            parent_idx: u32::from_le_bytes(raw[0..4].try_into().unwrap()),
            name_offset: u32::from_le_bytes(raw[4..8].try_into().unwrap()),
            modified_secs: u32::from_le_bytes(raw[8..12].try_into().unwrap()),
            size_lo: u32::from_le_bytes(raw[12..16].try_into().unwrap()),
            name_len: u16::from_le_bytes(raw[16..18].try_into().unwrap()),
            flags: u16::from_le_bytes(raw[18..20].try_into().unwrap()),
        };
        if !e.is_deleted() {
            active += 1;
        }
        entries.push(e);
    }

    let names_len = read_u64(&mut r)? as usize;
    let mut names = vec![0u8; names_len];
    r.read_exact(&mut names)?;

    let large_count = read_u32(&mut r)? as usize;
    let mut large_sizes = std::collections::HashMap::with_capacity(large_count);
    for _ in 0..large_count {
        let idx = read_u32(&mut r)?;
        let sz = read_u64(&mut r)?;
        large_sizes.insert(idx, sz);
    }

    let idx = CompactIndex::from_parts(volumes, entries, names, large_sizes);
    let _ = active;
    Ok(idx)
}

fn read_u32<R: Read>(r: &mut R) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64<R: Read>(r: &mut R) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::NO_PARENT;

    #[test]
    fn roundtrip_snapshot() {
        let mut idx = CompactIndex::new();
        let v = idx.ensure_volume("C:");
        let d = idx.add_entry(v, NO_PARENT, "Users", true, false, false, false, false, 100, 0);
        idx.add_entry(v, d, "测试文件.txt", false, false, false, false, false, 1767150000, 5_000_000_000);

        let tmp = std::env::temp_dir().join("flashfind_test_snapshot.ffdb");
        save_snapshot(&idx, &tmp).unwrap();
        let loaded = load_snapshot(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.resolve_path(1), r"C:\Users\测试文件.txt");
        assert_eq!(loaded.entry_size(1), 5_000_000_000);
    }
}
