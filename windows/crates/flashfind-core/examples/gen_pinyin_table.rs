//! Generates a compact (~50 KB) pure-offline CJK -> Pinyin binary lookup table
//! covering all 20,992 Unicode CJK Unified Ideographs (U+4E00..=U+9FFF) + heteronyms
//! for the FlashFind Android app (`android/app/src/main/assets/pinyin_table.bin`).

use pinyin::ToPinyinMulti;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

fn main() {
    let mut syllables: Vec<String> = Vec::new();
    let mut syl_map: HashMap<String, u16> = HashMap::new();

    let mut get_id = |s: &str| -> u16 {
        if let Some(&id) = syl_map.get(s) {
            return id;
        }
        let id = syllables.len() as u16;
        syllables.push(s.to_string());
        syl_map.insert(s.to_string(), id);
        id
    };

    const START: u32 = 0x4E00;
    const END: u32 = 0x9FFF;
    const COUNT: usize = (END - START + 1) as usize; // 20,992

    let mut primary = vec![0xFFFFu16; COUNT];
    let mut heteronyms: Vec<(u16, u16)> = Vec::new();

    for cp in START..=END {
        let Some(ch) = char::from_u32(cp) else {
            continue;
        };
        let Some(multi) = ch.to_pinyin_multi() else {
            continue;
        };
        let mut seen: Vec<u16> = Vec::new();
        for py in multi {
            let plain = py.plain();
            if plain.is_empty() || !plain.is_ascii() {
                continue;
            }
            let id = get_id(plain);
            if !seen.contains(&id) {
                seen.push(id);
            }
        }
        let idx = (cp - START) as usize;
        if let Some(&first) = seen.first() {
            primary[idx] = first;
            for &alt in seen.iter().skip(1).take(3) {
                heteronyms.push((idx as u16, alt));
            }
        }
    }

    let out_path = Path::new(r"d:\123456\FlashFind\android\app\src\main\assets\pinyin_table.bin");
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut w = BufWriter::new(File::create(out_path).unwrap());

    // Header: Magic "FFPY" (4B) + syllable_count (u16) + count (u16) + hetero_count (u32)
    w.write_all(b"FFPY").unwrap();
    w.write_all(&(syllables.len() as u16).to_be_bytes()).unwrap();
    w.write_all(&(COUNT as u16).to_be_bytes()).unwrap();
    w.write_all(&(heteronyms.len() as u32).to_be_bytes()).unwrap();

    // Syllable dictionary
    for s in &syllables {
        let b = s.as_bytes();
        w.write_all(&[b.len() as u8]).unwrap();
        w.write_all(b).unwrap();
    }
    // Primary table (20,992 x u16 big-endian for DataInputStream direct read)
    for &id in &primary {
        w.write_all(&id.to_be_bytes()).unwrap();
    }
    // Heteronyms table
    for &(off, alt_id) in &heteronyms {
        w.write_all(&off.to_be_bytes()).unwrap();
        w.write_all(&alt_id.to_be_bytes()).unwrap();
    }
    w.flush().unwrap();

    let sz = fs::metadata(out_path).unwrap().len();
    println!(
        "Generated pinyin_table.bin: {} syllables, {} primary CJK, {} heteronyms, {} bytes",
        syllables.len(),
        COUNT,
        heteronyms.len(),
        sz
    );
}
