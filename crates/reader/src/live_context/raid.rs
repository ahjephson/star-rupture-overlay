//! Exact-build Monolith fragment reads. Candidates are indexed from the world's Mass directory.
#[path = "raid/unlock.rs"]
mod unlock;
pub(crate) use unlock::Unlock;

use super::{
    Resident, StrongStamp, finite,
    landmarks::{
        bytes,
        core_positions::{array, entity_position, pointer},
        stable_payload as stable, u32_at, u64_at,
    },
    strong_stamp,
};
use crate::{RuntimeCache, platform};
use anyhow::{Context, Result, ensure};
use jmap_dumper::{
    mem::{Ctx, Ptr},
    objects::UStruct,
};
use starrupture_observation_model::raid::Monolith;
use std::collections::{HashMap, HashSet};

const FRAGMENT: &str = "/Script/Chimera.CrAlienObeliskFragment";
const DESCRIPTOR: usize = 144;
// Group nearby candidates for the display. This band is unrelated to the game's launch rules.
const NEARBY_DISTANCE_BAND: f64 = 10_000.0;
const MAX_POSITION_LOOKUPS: usize = 96;

#[derive(Default)]
pub(crate) struct Bindings {
    manager: u64,
    directory: Vec<u8>,
    columns: Vec<(u64, u64)>,
    fragment: Option<Fragment>,
    positions: HashMap<u64, [f64; 2]>,
}

struct Fragment {
    stamp: StrongStamp,
    stride: usize,
    charge: usize,
    state: usize,
    states: [u32; 5],
}

impl Fragment {
    async fn bind(ctx: &Ctx, address: u64) -> Result<Self> {
        use jmap::EClassCastFlags as K;
        use jmap_dumper::objects::{FNameData, ZEnumProperty};

        let stamp = strong_stamp(ctx, address).await?;
        ensure!(crate::path(ctx, address).await? == FRAGMENT, "Monolith fragment identity");
        let ty = Ptr::<UStruct>::new(address, ctx.clone())?;
        let size = ty.properties_size().read().await?;
        let align: u16 = ctx.read(address + 0x5c).await?;
        ensure!(
            (8..=256).contains(&size) && align.is_power_of_two() && align <= 256,
            "Monolith fragment layout"
        );
        let charge = crate::codex::field(ctx, address, "ChargeValue").await?;
        let state = crate::codex::field(ctx, address, "State").await?;
        ensure!(
            charge.zfield().cast_flags().await?.contains(K::CASTCLASS_FFloatProperty)
                && state.zfield().cast_flags().await?.contains(K::CASTCLASS_FEnumProperty),
            "Monolith charge/state types"
        );
        let enumeration =
            state.cast::<ZEnumProperty>().enum_().read().await?.context("Monolith state enum")?;
        let enum_stamp = strong_stamp(ctx, enumeration.address()).await?;
        ensure!(
            crate::path(ctx, enumeration.address()).await?
                == "/Script/Chimera.ECrAlienObeliskState",
            "Monolith state enum identity"
        );
        let names = ctx.get_struct("UEnum");
        let offset = |name| names.members.iter().find(|m| m.name == name).map(|m| m.offset);
        let span = offset("CppForm")
            .zip(offset("Names"))
            .and_then(|(end, start)| end.checked_sub(start))
            .context("Monolith enum layout")?;
        let count = if span >= 24 {
            enumeration.names().cast::<FNameData>().num_values().read().await?
        } else {
            i32::try_from(enumeration.names().len().await?)?
        };
        ensure!((5..=32).contains(&count), "Monolith enum count");
        let values = enumeration.read_names().await?;
        ensure!(values.len() == count as usize, "Monolith enum changed");
        let states = state_values(&values)?;
        let offset = async |property: jmap_dumper::mem::Ptr<jmap_dumper::objects::ZProperty>| -> Result<usize> {
            let offset = property.offset_internal().read().await?;
            ensure!(
                property.element_size().read().await? == 4
                    && offset % 4 == 0
                    && (0..=size - 4).contains(&offset),
                "Monolith field bounds"
            );
            Ok(offset as usize)
        };
        let charge = offset(charge).await?;
        let state = offset(state).await?;
        ensure!(
            charge != state
                && strong_stamp(ctx, address).await? == stamp
                && strong_stamp(ctx, enumeration.address()).await? == enum_stamp,
            "Monolith binding changed"
        );
        Ok(Self {
            stamp,
            stride: (size as usize).next_multiple_of(align as usize),
            charge,
            state,
            states,
        })
    }
}

fn state_values(values: &[(String, i64)]) -> Result<[u32; 5]> {
    let mut states = [0; 5];
    for (slot, name) in states.iter_mut().zip([
        "Disabled",
        "Cooldown",
        "Enabled",
        "EnabledAndVisiblyCharged",
        "AttackInProgress",
    ]) {
        let mut matches =
            values.iter().filter(|(candidate, _)| candidate.rsplit("::").next() == Some(name));
        let (_, value) = matches.next().context("Missing Monolith state")?;
        ensure!(matches.next().is_none(), "Ambiguous Monolith state");
        *slot = u32::try_from(*value)?;
    }
    ensure!(
        states.iter().collect::<HashSet<_>>().len() == states.len(),
        "Duplicate Monolith state value"
    );
    Ok(states)
}

impl Resident {
    pub(crate) async fn raid_snapshot(
        &self,
        process: &platform::Process,
        base: &RuntimeCache,
        cache: &mut Bindings,
    ) -> Result<(f64, Vec<Monolith>)> {
        self.guard(process, base).await?;
        let ctx = &self.ctx;
        let mass = &self.record.core_positions.as_ref().context("Mass binding unavailable")?.mass;
        let stamp = strong_stamp(ctx, mass.address).await?;
        let world = self.world_address();
        ensure!(
            stamp.basic == *mass && ctx.read::<u64>(mass.address + 32).await? == world,
            "Monolith Mass subsystem ownership"
        );
        let manager_slot = mass.address + 0x38;
        let manager = pointer(ctx.read(manager_slot).await?)?;
        let directory_slot = manager + 0x110;
        let (header, directory) = array::<16>(ctx, directory_slot, 4096).await?;
        if cache.manager != manager || cache.directory != directory {
            let mut types = HashMap::new();
            let mut columns = Vec::new();
            let mut fragment = None;
            let mut budget = 65_536;
            for row in directory.as_chunks::<16>().0 {
                let archetype = pointer(u64_at(row, 0))?;
                let config_slot = archetype + 0x1b0;
                let config = bytes::<16>(ctx, config_slot).await?;
                let count = u32_at(&config, 8) as usize;
                ensure!(count <= 512 && count <= budget, "Monolith archetype metadata budget");
                budget -= count;
                let configs = if u64_at(&config, 0) == 0 {
                    archetype + 0xb0
                } else {
                    pointer(u64_at(&config, 0))?
                };
                let mut table = vec![0; count * 16];
                if !table.is_empty() {
                    ctx.read_buf(configs, &mut table).await?;
                }
                for (index, entry) in table.as_chunks::<16>().0.iter().enumerate() {
                    let ty = pointer(u64_at(entry, 0))?;
                    let matched = if let Some(value) = types.get(&ty) {
                        *value
                    } else {
                        let matched = crate::path(ctx, ty).await? == FRAGMENT;
                        types.insert(ty, matched);
                        matched
                    };
                    if matched {
                        if fragment.is_none() {
                            fragment = Some(Fragment::bind(ctx, ty).await?);
                        }
                        ensure!(fragment.as_ref().is_some_and(|f| f.stamp.basic.address == ty));
                        columns.push((archetype, index as u64));
                    }
                }
                ensure!(
                    bytes::<16>(ctx, config_slot).await? == config,
                    "Monolith archetype changed"
                );
            }
            stable(ctx, u64_at(&header, 0), &directory).await?;
            ensure!(
                bytes::<16>(ctx, directory_slot).await? == header
                    && ctx.read::<u64>(manager_slot).await? == manager
            );
            *cache = Bindings {
                manager,
                directory,
                columns,
                fragment,
                positions: HashMap::new(),
            };
        }
        let fragment = cache.fragment.as_ref().context("Monolith archetype unavailable")?;
        let ty = fragment.stamp.basic.address;
        let clock_slot = world + self.bindings.clocks.simulation_seconds;
        let start = finite(ctx.read::<f64>(clock_slot).await?)?;
        let mut rows = Vec::new();
        let mut handles = HashSet::new();
        let mut chunk_budget = 256;
        for &(archetype, index) in &cache.columns {
            let configs = bytes::<16>(ctx, archetype + 0x1b0).await?;
            ensure!(index < u64::from(u32_at(&configs, 8)));
            let config_at = if u64_at(&configs, 0) == 0 {
                archetype + 0xb0
            } else {
                pointer(u64_at(&configs, 0))?
            } + index * 16;
            let config = bytes::<16>(ctx, config_at).await?;
            let offset = u32_at(&config, 8) as u64;
            ensure!(u64_at(&config, 0) == ty && offset <= 16 * 1024 * 1024);
            let slot = archetype + 0x1c0;
            let (chunks, descriptors) = array::<DESCRIPTOR>(ctx, slot, chunk_budget).await?;
            chunk_budget -= descriptors.len() / DESCRIPTOR;
            for desc in descriptors.as_chunks::<DESCRIPTOR>().0 {
                let count = u32_at(desc, 16) as usize;
                if count == 0 {
                    continue;
                }
                ensure!(
                    rows.len() + count <= 256
                        && count <= ctx.read::<u32>(archetype + 0x2a8).await? as usize
                );
                let base = pointer(u64_at(desc, 0))?;
                let mut ids = vec![0; count * 8];
                let mut data = vec![0; count * fragment.stride];
                ctx.read_buf(base, &mut ids).await?;
                ctx.read_buf(base + offset, &mut data).await?;
                for (id, value) in
                    ids.as_chunks::<8>().0.iter().zip(data.chunks_exact(fragment.stride))
                {
                    let handle = u64_at(id, 0);
                    let charge = f32::from_bits(u32_at(value, fragment.charge));
                    let native_state = u32_at(value, fragment.state);
                    let state = fragment
                        .states
                        .iter()
                        .position(|&state| state == native_state)
                        .context("Unrecognised Monolith state")?
                        as u32;
                    ensure!(
                        handle as u32 != 0
                            && handle >> 32 != 0
                            && handles.insert(handle)
                            && (0.0..=1.0).contains(&charge),
                        "Invalid Monolith sample"
                    );
                    rows.push(Monolith {
                        handle,
                        charge,
                        state,
                    });
                }
                stable(ctx, base, &ids).await?;
            }
            stable(ctx, u64_at(&chunks, 0), &descriptors).await?;
            ensure!(
                bytes::<16>(ctx, slot).await? == chunks
                    && bytes::<16>(ctx, archetype + 0x1b0).await? == configs
                    && bytes::<16>(ctx, config_at).await? == config
            );
        }
        let time = finite(ctx.read::<f64>(clock_slot).await?)?;
        stable(ctx, u64_at(&header, 0), &cache.directory).await?;
        ensure!(
            (0.0..=0.5).contains(&(time - start))
                && bytes::<16>(ctx, directory_slot).await? == header
                && strong_stamp(ctx, ty).await? == fragment.stamp
                && ctx.read::<u64>(manager_slot).await? == manager
                && strong_stamp(ctx, mass.address).await? == stamp
                && ctx.read::<u64>(mass.address + 32).await? == world,
            "Monolith observation changed"
        );
        self.guard(process, base).await?;
        cache.positions.retain(|handle, _| handles.contains(handle));
        Ok((time, rows))
    }

    pub(crate) async fn local_raid_snapshot(
        &self,
        process: &platform::Process,
        base: &RuntimeCache,
        cache: &mut Bindings,
    ) -> Result<(f64, Vec<Monolith>)> {
        let (time, mut rows) = self.raid_snapshot(process, base, cache).await?;
        // The active-raid status is global and needs no position lookup.
        if rows.iter().any(|row| row.state == 4) {
            return Ok((time, rows));
        }
        if rows.iter().all(|row| row.state == 0) {
            return Ok((time, Vec::new()));
        }

        let ctx = &self.ctx;
        let origin = self.world_address() + self.bindings.clocks.world_origin;
        ensure!(
            crate::compass::origin(ctx, origin).await? == [0; 3],
            "Unsupported raid coordinates"
        );
        if rows.iter().any(|row| !cache.positions.contains_key(&row.handle)) {
            self.cache_monolith_positions(cache, &rows).await?;
        }
        let player = crate::sample_context(process, base, ctx.clone()).await?.position;
        ensure!(
            crate::compass::origin(ctx, origin).await? == [0; 3],
            "Raid coordinate origin changed"
        );
        self.guard(process, base).await?;
        retain_nearby(&mut rows, &cache.positions, [player.x, player.y]);
        Ok((time, rows))
    }

    async fn cache_monolith_positions(
        &self,
        cache: &mut Bindings,
        rows: &[Monolith],
    ) -> Result<()> {
        ensure!(rows.len() <= MAX_POSITION_LOOKUPS, "Monolith position lookup budget");
        let ctx = &self.ctx;
        let binding = self.record.core_positions.as_ref().context("Monolith transform binding")?;
        let transform = strong_stamp(ctx, binding.transform.address).await?;
        let ty = transform.basic.address;
        let align: u16 = ctx.read(ty + 0x5c).await?;
        ensure!(
            transform.basic == binding.transform
                && ctx.read::<u32>(ty + 0x58).await? == 96
                && align.is_power_of_two()
                && align <= 256,
            "Monolith transform layout changed"
        );
        let stride = 96u64.next_multiple_of(u64::from(align));
        let manager = cache.manager;
        let pages_slot = pointer(manager)? + 0x30;
        let pages = bytes::<24>(ctx, pages_slot).await?;
        let page_size = u32_at(&pages, 0);
        let page_count = u32_at(&pages, 4);
        ensure!(page_size.is_power_of_two() && page_size <= 1_048_576 && page_count <= 4096);
        let table = pointer(u64_at(&pages, 16))?;
        let mut positions = Vec::new();
        for row in rows.iter().filter(|row| !cache.positions.contains_key(&row.handle)) {
            let point = entity_position(ctx, table, page_size, page_count, row.handle, ty, stride)
                .await
                .context("Monolith position unavailable")?;
            positions.push((row.handle, point));
        }
        stable(ctx, pages_slot, &pages).await?;
        ensure!(
            strong_stamp(ctx, ty).await? == transform
                && ctx.read::<u64>(binding.mass.address + 0x38).await? == manager,
            "Monolith position storage changed"
        );
        cache.positions.extend(positions);
        Ok(())
    }
}

fn retain_nearby(rows: &mut Vec<Monolith>, positions: &HashMap<u64, [f64; 2]>, player: [f64; 2]) {
    let distance = |row: &Monolith| {
        let [x, y] = positions[&row.handle];
        (x - player[0]).hypot(y - player[1])
    };
    let Some(closest) = rows.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))) else {
        return;
    };
    // An inactive landmark only hands off to a Monolith genuinely near the player.
    let limit = if closest.state == 0 {
        NEARBY_DISTANCE_BAND
    } else {
        distance(closest) + NEARBY_DISTANCE_BAND
    };
    rows.retain(|row| row.state != 0 && distance(row) <= limit);
}

#[cfg(test)]
mod live_test {
    use super::*;
    use starrupture_observation_model::shutdown::StopSignal;
    use std::{path::PathBuf, sync::Arc, time::Instant};

    #[test]
    fn isolated_monolith_replaces_distant_ready_charge() {
        use starrupture_observation_model::raid::{Estimate, Status};

        let monolith = |handle, charge| Monolith {
            handle,
            charge,
            state: 3,
        };
        let positions =
            HashMap::from([(1, [2_100.0, 0.0]), (2, [46_000.0, 0.0]), (3, [45_000.0, 0.0])]);
        let candidates = vec![monolith(1, 0.49224), monolith(2, 0.5), monolith(3, 0.48)];
        let mut estimate = Estimate::default();
        let mut local = candidates.clone();
        retain_nearby(&mut local, &positions, [0.0, 0.0]);
        assert_eq!(local.len(), 1);
        assert_eq!(
            estimate.update(0.0, &local),
            Some(Status::Charging {
                percent: 98,
                seconds: Some(132),
                paused: false,
            })
        );

        let mut local = candidates;
        retain_nearby(&mut local, &positions, [45_000.0, 0.0]);
        assert_eq!(local.len(), 2);
        assert_eq!(estimate.update(1.0, &local), Some(Status::Ready));
    }

    #[test]
    fn inactive_nearest_only_hands_off_to_an_active_monolith_within_100_metres() {
        let inactive = Monolith {
            handle: 1,
            charge: 0.0,
            state: 0,
        };
        let active = Monolith {
            handle: 2,
            charge: 0.5,
            state: 3,
        };
        let positions = HashMap::from([(1, [1_800.0, 0.0]), (2, [10_100.0, 0.0])]);

        let mut local = vec![inactive, active];
        retain_nearby(&mut local, &positions, [0.0, 0.0]);
        assert!(local.is_empty());
        use starrupture_observation_model::raid::{Estimate, Status};
        assert_eq!(Estimate::default().update(0.0, &local), Some(Status::NoNearbyMonolith));

        let mut local = vec![inactive, active];
        retain_nearby(&mut local, &positions, [100.0, 0.0]);
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].handle, active.handle);
    }

    #[test]
    #[ignore = "requires a loaded StarRupture world and an expected Base Core upgrade state"]
    fn read_base_attack_unlock_from_current_world() {
        let directory =
            PathBuf::from(std::env::var_os("OVERLAY_RAID_TEST_CACHE").expect("private test cache"));
        let expected =
            std::env::var("OVERLAY_RAID_EXPECT_UNLOCK").unwrap().parse::<bool>().unwrap();
        std::fs::create_dir_all(&directory).unwrap();
        let budget = platform::ReadBudget::new(Arc::new(StopSignal::default()));
        smol::block_on(async {
            budget.renew(60_000);
            let process = platform::find_game(budget.clone()).unwrap();
            let base = crate::overlay_stream::load_base(&process, &directory).await.unwrap();
            let resident = Resident::open(&process, &base, &directory).await.unwrap();
            let mut unlock = Unlock::default();
            for _ in 0..2 {
                budget.renew(250);
                let admitted = resident.raid_unlocked(&process, &base, &mut unlock).await.unwrap();
                assert_eq!(admitted, expected);
            }
        });
    }

    #[test]
    #[ignore = "requires an open supported StarRupture gameplay world"]
    fn read_monoliths_from_current_world() {
        let directory =
            PathBuf::from(std::env::var_os("OVERLAY_RAID_TEST_CACHE").expect("private test cache"));
        std::fs::create_dir_all(&directory).unwrap();
        let budget = platform::ReadBudget::new(Arc::new(StopSignal::default()));
        smol::block_on(async {
            budget.renew(60_000);
            let process = platform::find_game(budget.clone()).unwrap();
            let base = crate::overlay_stream::load_base(&process, &directory).await.unwrap();
            let resident = Resident::open(&process, &base, &directory).await.unwrap();
            let mut cache = Bindings::default();
            let mut last_time = 0.0;
            let mut estimate = starrupture_observation_model::raid::Estimate::default();
            for _ in 0..4 {
                budget.renew(250);
                let started = Instant::now();
                let (time, rows) =
                    resident.local_raid_snapshot(&process, &base, &mut cache).await.unwrap();
                assert!(time >= last_time);
                last_time = time;
                let enabled = rows.iter().filter(|r| r.state != 0).count();
                eprintln!(
                    "Local Monoliths {}, enabled {}, status {:?}, read {:.3} ms",
                    rows.len(),
                    enabled,
                    estimate.update(time, &rows),
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
        });
    }

    #[test]
    #[ignore = "requires a supported gameplay world with an enabled Monolith and no active raid"]
    fn raid_samples_arrive_with_wave_timer_off() {
        use crate::overlay_stream::{Features, run_with_features};
        use starrupture_observation_model::overlay_stream::Payload;
        use std::time::Duration;

        let directory =
            PathBuf::from(std::env::var_os("OVERLAY_RAID_TEST_CACHE").expect("private test cache"));
        let stop = Arc::new(StopSignal::default());
        let deadline = stop.clone();
        let watchdog = std::thread::spawn(move || {
            deadline.wait_until(Instant::now() + Duration::from_secs(45));
            deadline.request();
        });
        let mut count = 0;
        let result = run_with_features(
            &directory,
            stop.clone(),
            |message| {
                match message.payload {
                    Payload::Raid(
                        starrupture_observation_model::overlay_stream::RaidReading::Sample(sample),
                    ) => {
                        assert!(sample.valid(crate::overlay_stream::clock_ms()));
                        eprintln!("Standalone readiness: {:?}", sample.status);
                        count += 1;
                        if count == 3 {
                            stop.request();
                        }
                    }
                    Payload::World(_) => anyhow::bail!("Wave reads enabled unexpectedly"),
                    _ => {}
                }
                Ok(())
            },
            |_| {},
            Features {
                wave: false,
                raid: true,
                tracker: None,
                setup: None,
                navigation: None,
            },
        );
        stop.request();
        watchdog.join().unwrap();
        result.unwrap();
        assert_eq!(count, 3, "Expected three live samples with Wave Timer disabled");
    }
}
