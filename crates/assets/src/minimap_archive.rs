//! Recover known minimap payloads from the archive's logical chunk layout.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
};

const BLOCK: u64 = 65536;
const ASSETS: &str = include_str!("minimap_payloads.txt");
// /Game/Chimera/UI/Map/Markers/T_UI_cave_mapIcon, inline 128px BC3 mip.
const QUARTZ_CAVE: &str = "4409248cb4e6a13f00000001 489 16384 3914a94ae9338a87179f01449c486597b0cf72ae548fe774284cf293d766350b";

pub(super) struct Payload {
    parts: Vec<(u64, usize)>,
}

impl Payload {
    pub(super) fn read(&self, file: &mut File, output: &mut [u8]) -> Result<()> {
        let mut at = 0;
        for &(offset, len) in &self.parts {
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(output.get_mut(at..at + len).context("Minimap payload size changed")?)?;
            at += len;
        }
        ensure!(at == output.len(), "Incomplete minimap payload");
        Ok(())
    }
}

fn integer(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |value, &byte| value * 256 + u64::from(byte))
}

pub(super) fn resolve(
    toc: &[u8],
    file: &mut File,
    cancelled: impl Fn() -> bool,
    terrain: bool,
) -> Result<(Vec<Payload>, Option<Payload>)> {
    super::super::archives::validate(toc, file.metadata()?.len())?;
    let count = integer(&toc[24..28]) as usize;
    let block_start =
        144 + count * 22 + 4 * (integer(&toc[84..88]) + integer(&toc[96..100])) as usize;
    let mut needed = BTreeMap::new();
    let mut specs = Vec::new();
    let rows = ASSETS.lines().filter(|_| terrain).chain([QUARTZ_CAVE]);
    for row in rows {
        let mut parts = row.split_ascii_whitespace();
        let id: [u8; 12] = hex::decode(parts.next().context("Minimap chunk ID")?)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Minimap chunk ID width"))?;
        let offset: u64 = parts.next().context("Minimap chunk offset")?.parse()?;
        let size: usize = parts.next().context("Minimap payload size")?.parse()?;
        let hash = parts.next().context("Minimap payload hash")?;
        needed.insert(id, None);
        specs.push((id, offset, size, hash));
    }
    ensure!(
        specs.len()
            == if terrain {
                72 + super::ICON_COUNT
            } else {
                1
            },
        "Minimap calibration count"
    );
    for (index, chunk) in toc[144..144 + count * 12].as_chunks::<12>().0.iter().enumerate() {
        if let Some(location) = needed.get_mut(chunk) {
            let at = 144 + count * 12 + index * 10;
            let read =
                |bytes: &[u8]| bytes.iter().fold(0, |value, &byte| value * 256 + u64::from(byte));
            *location = Some((read(&toc[at..at + 5]), read(&toc[at + 5..at + 10])));
        }
    }
    let mut payloads = Vec::with_capacity(specs.len());
    let mut cave = None;
    let required = specs.len() - 1;
    for (index, (id, offset, size, hash)) in specs.into_iter().enumerate() {
        ensure!(!cancelled(), "Minimap asset validation cancelled");
        let mut lookup = || -> Result<Payload> {
            let (start, len) = needed[&id].context("Minimap chunk missing from updated archive")?;
            ensure!(offset + size as u64 <= len, "Minimap chunk length changed");
            let mut virtual_at = start + offset;
            let end = virtual_at + size as u64;
            let mut parts = Vec::new();
            while virtual_at < end {
                let block = block_start + (virtual_at / BLOCK) as usize * 12;
                let within = virtual_at % BLOCK;
                let length = (BLOCK - within).min(end - virtual_at);
                ensure!(
                    within + length <= integer(&toc[block + 5..block + 8]),
                    "Minimap payload crosses a short block"
                );
                parts.push((integer(&toc[block..block + 5]) + within, length as usize));
                virtual_at += length;
            }
            let payload = Payload {
                parts,
            };
            let mut bytes = vec![0; size];
            payload.read(file, &mut bytes)?;
            ensure!(hex::encode(Sha256::digest(bytes)) == hash, "Minimap texture payload changed");
            Ok(payload)
        };
        if index == required {
            cave = lookup().ok();
        } else {
            payloads.push(lookup()?);
        }
    }
    Ok((payloads, cave))
}
