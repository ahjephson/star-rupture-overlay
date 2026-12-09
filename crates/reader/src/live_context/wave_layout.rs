//! Small native proofs anchored to registered Unreal functions.
use anyhow::{Context, Result, ensure};
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use jmap_dumper::mem::Ctx;
use std::collections::BTreeSet;

async fn direct_calls(ctx: &Ctx, wrapper: u64) -> Result<BTreeSet<u64>> {
    let image = ctx.image_base_address;
    ensure!((image..image + 0x20000000).contains(&wrapper), "Wave wrapper outside image");
    let mut bytes = [0; 256];
    ctx.read_buf(wrapper, &mut bytes).await?;
    let mut targets = BTreeSet::new();
    let mut decoder = Decoder::with_ip(64, &bytes, wrapper, DecoderOptions::NONE);
    let mut visited = BTreeSet::new();
    while decoder.can_decode() && visited.insert(decoder.ip()) {
        let instruction = decoder.decode();
        if instruction.is_invalid() || instruction.mnemonic() == Mnemonic::Ret {
            break;
        }
        let jump = instruction.is_jmp_short_or_near();
        if jump
            || (instruction.mnemonic() == Mnemonic::Call
                && instruction.op0_kind() == OpKind::NearBranch64)
        {
            let target = instruction.near_branch_target();
            ensure!((image..image + 0x20000000).contains(&target), "Wave method outside image");
            if jump && (wrapper..wrapper + bytes.len() as u64).contains(&target) {
                decoder.set_position((target - wrapper) as usize)?;
                decoder.set_ip(target);
            } else {
                targets.insert(target);
                if jump {
                    break;
                }
            }
        }
    }
    Ok(targets)
}

fn decoded(bytes: &[u8], address: u64) -> Vec<Instruction> {
    Decoder::with_ip(64, bytes, address, DecoderOptions::NONE).into_iter().collect()
}

fn pause_branch(bytes: &[u8], address: u64, time: u64, pauser: u64) -> Option<u64> {
    let instructions = decoded(bytes, address);
    instructions.windows(5).find_map(|w| {
        let [cmp, test, load, compare, jump] = w else {
            return None;
        };
        if cmp.mnemonic() != Mnemonic::Cmp
            || cmp.op0_kind() != OpKind::Memory
            || cmp.memory_base() != Register::RAX
            || cmp.memory_displacement64() != pauser
            || cmp.op1_kind() != OpKind::Immediate8to64
            || cmp.immediate8() != 0
            || test.mnemonic() != Mnemonic::Je
        {
            return None;
        }
        (load.mnemonic() == Mnemonic::Movsd
            && load.op0_register() == Register::XMM0
            && load.memory_base() == Register::RBX
            && compare.mnemonic() == Mnemonic::Comisd
            && compare.op0_register() == Register::XMM0
            && compare.memory_base() == Register::RBX
            && compare.memory_displacement64() == time
            && jump.mnemonic() == Mnemonic::Jbe
            && instructions.iter().any(|i| {
                i.ip() == jump.near_branch_target()
                    && i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == Register::AL
                    && i.op1_kind() == OpKind::Immediate8
                    && i.immediate8() == 1
            })
            && (512..8192).contains(&load.memory_displacement64()))
        .then_some(load.memory_displacement64())
    })
}

pub(super) async fn pause_offset(ctx: &Ctx, wrapper: u64, time: u64, pauser: u64) -> Result<u64> {
    let mut candidates = BTreeSet::new();
    for address in direct_calls(ctx, wrapper).await? {
        let mut bytes = [0; 160];
        ctx.read_buf(address, &mut bytes).await?;
        if let Some(offset) = pause_branch(&bytes, address, time, pauser) {
            candidates.insert(offset);
        }
    }
    ensure!(candidates.len() == 1, "Native pause delay proof unavailable or ambiguous");
    Ok(*candidates.first().unwrap())
}

#[derive(Clone, Copy)]
pub(crate) struct PhaseFields {
    pub implementation: u64,
    pub start: u64,
}

pub(super) async fn phase_fields(
    ctx: &Ctx,
    progress: u64,
    elapsed: u64,
    time: u64,
) -> Result<PhaseFields> {
    let mut implementation = BTreeSet::new();
    for address in direct_calls(ctx, progress).await? {
        let mut bytes = [0; 20];
        ctx.read_buf(address, &mut bytes).await?;
        if bytes.starts_with(&[0x48, 0x8b, 0x89])
            && bytes[7..]
                == [0x48, 0x85, 0xc9, 0x75, 0x04, 0x0f, 0x57, 0xc0, 0xc3, 0x48, 0x8b, 0x01, 0x48]
        {
            let offset = u32::from_le_bytes(bytes[3..7].try_into()?);
            let mut dispatch = [0; 2];
            ctx.read_buf(address + 20, &mut dispatch).await?;
            if dispatch == [0xff, 0x60] {
                ensure!(
                    ctx.read::<u8>(address + 22).await? == 0x18,
                    "Phase progress dispatch changed"
                );
                implementation.insert(u64::from(offset));
            }
        }
    }
    let mut starts = BTreeSet::new();
    for address in direct_calls(ctx, elapsed).await? {
        let mut bytes = [0; 96];
        ctx.read_buf(address, &mut bytes).await?;
        let code = decoded(&bytes, address);
        for window in code
            .iter()
            .take_while(|i| i.mnemonic() != Mnemonic::Ret && !i.is_invalid())
            .collect::<Vec<_>>()
            .windows(2)
        {
            let [load, sub] = window else {
                continue;
            };
            if load.mnemonic() == Mnemonic::Movsd
                && load.op0_register() == Register::XMM0
                && load.memory_base() == Register::RAX
                && load.memory_displacement64() == time
                && sub.mnemonic() == Mnemonic::Subsd
                && sub.op0_register() == Register::XMM0
                && sub.memory_base() == Register::RBX
            {
                starts.insert(sub.memory_displacement64());
            }
        }
    }
    ensure!(
        implementation.len() == 1 && starts.len() == 1,
        "Phase field proof unavailable or ambiguous"
    );
    let implementation = *implementation.first().context("Phase implementation field")?;
    let start = *starts.first().context("Phase start field")?;
    ensure!(
        implementation == 0x1f8 && (8..=0x400).contains(&start) && start.is_multiple_of(8),
        "Unsupported phase field layout"
    );
    Ok(PhaseFields {
        implementation,
        start,
    })
}
