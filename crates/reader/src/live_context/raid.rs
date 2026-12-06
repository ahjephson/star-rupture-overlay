//! Exact-build Monolith fragment reads. Candidates are indexed from the world's Mass directory.
use super::{
    Resident, StrongStamp, finite,
    landmarks::{
        self, bytes,
        core_positions::{array, pointer},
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

#[derive(Default)]
pub(crate) struct Bindings {
    manager: u64,
    directory: Vec<u8>,
    columns: Vec<(u64, u64)>,
    fragment: Option<Fragment>,
}

struct Fragment {
    stamp: StrongStamp,
    stride: usize,
}

impl Fragment {
    async fn bind(ctx: &Ctx, address: u64) -> Result<Self> {
        let ty = Ptr::<UStruct>::new(address, ctx.clone())?;
        let size = ty.properties_size().read().await?;
        let align: u16 = ctx.read(address + 0x5c).await?;
        ensure!(
            (52..=256).contains(&size) && align.is_power_of_two() && align <= 256,
            "Monolith fragment layout"
        );
        let mut properties = ty.properties(false);
        let mut checked = [false; 2];
        for _ in 0..64 {
            let Some(property) = properties.next().await else {
                break;
            };
            let property = property?;
            let name = property.zfield().name_private().read().await?;
            let index = match name.as_str() {
                "ChargeValue" => 0,
                "State" => 1,
                _ => continue,
            };
            checked[index] = property.element_size().read().await? == 4
                && property.offset_internal().read().await? == [8, 44][index]
                && property.array_dim().read().await? == 1;
        }
        ensure!(checked == [true, true], "Monolith charge/state fields changed");
        Ok(Self {
            stamp: strong_stamp(ctx, address).await?,
            stride: (size as usize).next_multiple_of(align as usize),
        })
    }
}

impl Resident {
    pub(crate) async fn raid_snapshot(
        &self,
        process: &platform::Process,
        base: &RuntimeCache,
        cache: &mut Bindings,
    ) -> Result<(f64, Vec<Monolith>)> {
        ensure!(
            self.record.identity.executable_sha256 == landmarks::BUILD,
            "Unsupported Monolith layout"
        );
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
                    let charge = f32::from_bits(u32_at(value, 8));
                    let state = u32_at(value, 44);
                    ensure!(
                        handle as u32 != 0
                            && handle >> 32 != 0
                            && handles.insert(handle)
                            && (0.0..=1.0).contains(&charge)
                            && state <= 4,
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
        Ok((time, rows))
    }
}

#[cfg(test)]
mod live_test {
    use super::*;
    use starrupture_observation_model::shutdown::StopSignal;
    use std::{path::PathBuf, sync::Arc, time::Instant};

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
            for _ in 0..4 {
                budget.renew(250);
                let started = Instant::now();
                let (time, rows) =
                    resident.raid_snapshot(&process, &base, &mut cache).await.unwrap();
                assert!(time >= last_time && !rows.is_empty());
                last_time = time;
                let enabled = rows.iter().filter(|r| r.state != 0).count();
                eprintln!(
                    "Monoliths {}, enabled {}, read {:.3} ms",
                    rows.len(),
                    enabled,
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
                    Payload::Raid(Some(sample)) => {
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
