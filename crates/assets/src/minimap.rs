//! Archive layout verified for the Update 3 minimap test build.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use starrupture_observation_model::compass::TerrainLayer;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub const TILE_SIZE: usize = 512;
pub const ICON_SIZE: usize = 128;
pub const ICON_COUNT: usize = 6;
pub type Tile = (usize, usize);

// Physical offsets of the two contiguous, uncompressed blocks for each 512 px BC1 mip.
// Rows are ordered north to south and columns west to east.
const INITIAL_OFFSETS: [[u64; 6]; 6] = [
    [47319406592, 47378069504, 47235602432, 47269124096, 47243982848, 47305439232],
    [47285884928, 47232808960, 47355721728, 47196493824, 47327787008, 47333373952],
    [47316613120, 47216048128, 47190906880, 47199287296, 47311026176, 47330580480],
    [47257950208, 47224428544, 47341754368, 47313819648, 47383656448, 47350134784],
    [47255156736, 47218841600, 47291471872, 47283091456, 47344547840, 47297058816],
    [47369689088, 47338960896, 47366895616, 47375276032, 47277504512, 47241189376],
];
// The game reuses the expanded row 1, column 5 asset at row 2, column 5.
const EXPANDED_OFFSETS: [[u64; 6]; 6] = [
    [47193700352, 47322200064, 47210461184, 47246776320, 47188113408, 47213254656],
    [47347341312, 47252363264, 47249569792, 47266330624, 47204874240, 47263537152],
    [47294265344, 47380862976, 47271917568, 47280297984, 47372482560, 47263537152],
    [47227222016, 47230015488, 47364102144, 47238395904, 47299852288, 47324993536],
    [47302645760, 47202080768, 47274711040, 47221635072, 47207667712, 47260743680],
    [47288678400, 47352928256, 47336167424, 47308232704, 47361308672, 47358515200],
];
const TOC_HASH: &str = "fc160f09d567cc09308c02aab8b42b3a5efe29fc25d703b5feba4583b2c77f87";
const TOC_BYTES: u64 = 15_929_482;
const UCAS_BYTES: u64 = 47_880_120_336;
const PLAYER_ICON: u64 = 9_212_891_136 + 497;
const PERSONAL_MARKER_ICON: u64 = 9_083_099_136 + 497;

const HABITAT_ICON: u64 = 9_212_762_609;
const BASE_CORE_ICON: u64 = 4_494_879_217;
const ZIPLINE_ICON: u64 = 999_315_945;
const TELEPORTER_ICON: u64 = 8_630_153_216 + 529;

pub struct Terrain(File);

impl Terrain {
    pub fn open(paks: &Path) -> Result<Self> {
        Self::open_cancellable(paks, || false)
    }

    pub fn open_cancellable(paks: &Path, cancelled: impl Fn() -> bool) -> Result<Self> {
        let mut toc = File::open(paks.join("pakchunk0-Windows.utoc"))?;
        ensure!(toc.metadata()?.len() == TOC_BYTES, "Minimap archive TOC size changed");
        let mut buffer = vec![0; 1024 * 1024];
        let mut remaining = TOC_BYTES as usize;
        let mut hash = Sha256::new();
        while remaining != 0 {
            ensure!(!cancelled(), "Minimap asset validation cancelled");
            let count = remaining.min(buffer.len());
            toc.read_exact(&mut buffer[..count])?;
            hash.update(&buffer[..count]);
            remaining -= count;
        }
        ensure!(
            toc.metadata()?.len() == TOC_BYTES && format!("{:x}", hash.finalize()) == TOC_HASH,
            "Minimap archive differs from the calibrated test build"
        );
        let file = File::open(paks.join("pakchunk0-Windows.ucas"))?;
        ensure!(file.metadata()?.len() == UCAS_BYTES, "Minimap archive size changed");
        Ok(Self(file))
    }

    pub fn tile(&mut self, layer: TerrainLayer, (x, y): Tile) -> Result<Vec<u8>> {
        let offsets = match layer {
            TerrainLayer::Initial => &INITIAL_OFFSETS,
            TerrainLayer::Expanded => &EXPANDED_OFFSETS,
        };
        let offset = *offsets
            .get(y)
            .and_then(|row| row.get(x))
            .ok_or_else(|| anyhow::anyhow!("Minimap tile out of range"))?;
        self.decode(offset, TILE_SIZE, false)
    }

    pub fn icons(&mut self) -> Result<[Vec<u8>; ICON_COUNT]> {
        let full = self.decode(ZIPLINE_ICON, TILE_SIZE, true)?;
        let mut zipline = vec![0; ICON_SIZE * ICON_SIZE * 4];
        for (i, pixel) in zipline.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let source = (i / ICON_SIZE * TILE_SIZE + i % ICON_SIZE) * 16;
            pixel.copy_from_slice(&full[source..source + 4]);
        }
        Ok([
            self.decode(PLAYER_ICON, ICON_SIZE, true)?,
            self.decode(PERSONAL_MARKER_ICON, ICON_SIZE, true)?,
            self.decode(HABITAT_ICON, ICON_SIZE, true)?,
            self.decode(BASE_CORE_ICON, ICON_SIZE, true)?,
            zipline,
            self.decode(TELEPORTER_ICON, ICON_SIZE, true)?,
        ])
    }

    fn decode(&mut self, offset: u64, side: usize, alpha: bool) -> Result<Vec<u8>> {
        let block_size = if alpha {
            16
        } else {
            8
        };
        let mut payload = vec![0; side * side / 16 * block_size];
        self.0.seek(SeekFrom::Start(offset))?;
        self.0.read_exact(&mut payload)?;
        let mut pixels = vec![0; side * side * 4];
        for (index, input) in payload.chunks_exact(block_size).enumerate() {
            let mut block = [0; 64];
            if alpha {
                bcdec_rs::bc3(input, &mut block, 16);
            } else {
                bcdec_rs::bc1(input, &mut block, 16);
            }
            let left = index % (side / 4) * 4;
            let top = index / (side / 4) * 4;
            for (y, row) in block.as_chunks::<16>().0.iter().enumerate() {
                for (x, rgba) in row.as_chunks::<4>().0.iter().enumerate() {
                    let at = ((top + y) * side + left + x) * 4;
                    pixels[at..at + 4].copy_from_slice(&[
                        rgba[2],
                        rgba[1],
                        rgba[0],
                        if alpha {
                            rgba[3]
                        } else {
                            255
                        },
                    ]);
                }
            }
        }
        Ok(pixels)
    }
}

pub fn game_paks(executable: &Path) -> Option<std::path::PathBuf> {
    let root = executable.parent()?.parent()?.parent()?;
    Some(root.join("Content").join("Paks"))
}

pub fn self_test(paks: &Path, directory: &Path) -> Result<()> {
    fs::create_dir_all(directory)?;
    let mut terrain = Terrain::open(paks)?;
    let names = ["player", "marker", "habitat", "base-core", "zipline", "teleporter"];
    for (name, icon) in names.into_iter().zip(terrain.icons()?) {
        ensure!(
            icon.as_chunks::<4>().0.iter().any(|p| p[3] == 0)
                && icon.as_chunks::<4>().0.iter().any(|p| p[3] == 255),
            "Expected transparent native icon"
        );
        fs::write(directory.join(format!("{name}.bgra")), icon)?;
    }
    for layer in [TerrainLayer::Initial, TerrainLayer::Expanded] {
        for y in 0..6 {
            for x in 0..6 {
                ensure!(terrain.tile(layer, (x, y))?.len() == TILE_SIZE * TILE_SIZE * 4);
            }
        }
    }
    Ok(())
}
