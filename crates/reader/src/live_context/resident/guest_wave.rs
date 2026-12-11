//! Client-side Wave Timer from the actor replicated by GameState.
use super::{Resident, StrongStamp, strong_stamp};
use crate::{RuntimeCache, error::ObservationConflict, path, platform};
use anyhow::{Context, Result, ensure};
use jmap::EPropertyFlags;
use starrupture_observation_model::observation::{
    Clocks, LiveContext, PauseState, Phase, PlayerContext, ReadWindow, ReplicatedWave, ViewMode,
    WaveObservation, WorldState,
};
use std::time::{SystemTime, UNIX_EPOCH};

const STATE: &str = "Chimera.CrGameStateBase";
const ACTOR: &str = "Chimera.CrWaveTimerActor";
const CLOCK: &str = "Engine.GameStateBase";

pub(super) struct Timer {
    state_actor: u64,
    deadline: u64,
    phase: u64,
    pause: super::super::runtime::BooleanField,
    replicated_clock: u64,
    clock_delta: u64,
    allocation: Option<StrongStamp>,
    previous: Option<ReplicatedWave>,
}

impl Timer {
    pub(super) fn new(record: &super::Bindings) -> Result<Self> {
        record.validate_fields(super::super::GUEST_CLOCK_FIELDS)?;
        let fields = [
            (STATE, "WaveTimerActor", 8),
            (ACTOR, "NextTime", 4),
            (ACTOR, "NextPhase", 4),
            (ACTOR, "bPause", 1),
        ];
        record.validate_fields(&fields)?;
        Ok(Self {
            state_actor: record.offset(STATE, "WaveTimerActor")?,
            deadline: record.offset(ACTOR, "NextTime")?,
            phase: record.offset(ACTOR, "NextPhase")?,
            pause: super::super::runtime::BooleanField {
                offset: record.offset(ACTOR, "bPause")?,
                mask: record.masks[&super::super::property_key(ACTOR, "bPause")],
            },
            replicated_clock: record.offset(CLOCK, "ReplicatedWorldTimeSecondsDouble")?,
            clock_delta: record.offset(CLOCK, "ServerWorldTimeSecondsDelta")?,
            allocation: None,
            previous: None,
        })
    }
}

fn observation(
    raw_phase: i32,
    deadline: f64,
    clock: f64,
    previous: Option<ReplicatedWave>,
) -> Result<ReplicatedWave> {
    ensure!(
        deadline.is_finite() && deadline >= 0.0 && deadline - clock <= 86400.0,
        "Invalid replicated wave deadline"
    );
    let phase = match raw_phase {
        0 => Phase::Waiting,
        1 => Phase::Moving,
        2 => Phase::Fadeout,
        3 => Phase::Growback,
        _ => anyhow::bail!("Unknown replicated wave phase"),
    };
    let mut fadeout_duration_seconds = None;
    if phase == Phase::Fadeout
        && let Some(previous) = previous
    {
        if previous.phase == Phase::Moving && (clock - previous.deadline_seconds).abs() <= 3.0 {
            let duration = deadline - previous.deadline_seconds;
            if (7.0..=86400.0).contains(&duration) {
                fadeout_duration_seconds = Some(duration);
            }
        } else if previous.phase == phase && previous.deadline_seconds == deadline {
            fadeout_duration_seconds = previous.fadeout_duration_seconds;
        }
    }
    Ok(ReplicatedWave {
        phase,
        deadline_seconds: deadline,
        fadeout_duration_seconds,
    })
}

impl Resident {
    pub(super) async fn guest_snapshot(
        &mut self,
        process: &platform::Process,
        base: &RuntimeCache,
    ) -> Result<LiveContext> {
        let started_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
        let menu_open = self.menu(process, base).await?.context(ObservationConflict::Wave)?;
        let timer = self.guest_wave.as_ref().context("Replicated wave layout unavailable")?;
        let ctx = &self.ctx;
        let actor = ctx.read::<u64>(self.state + timer.state_actor).await?;
        ensure!(actor != 0, "Replicated timer actor has not initialized");
        let allocation = strong_stamp(ctx, actor).await?;
        let same_actor = timer.allocation.as_ref() == Some(&allocation);
        if !same_actor {
            ensure!(
                path(ctx, allocation.basic.class).await? == "/Script/Chimera.CrWaveTimerActor",
                "Unexpected replicated timer class"
            );
            for (class, name, offset, size) in [
                (
                    crate::stamp(ctx, self.state).await?.class,
                    "WaveTimerActor",
                    timer.state_actor,
                    8,
                ),
                (allocation.basic.class, "NextTime", timer.deadline, 4),
                (allocation.basic.class, "NextPhase", timer.phase, 4),
                (allocation.basic.class, "bPause", timer.pause.offset, 1),
            ] {
                let property = crate::codex::field(ctx, class, name).await?;
                ensure!(
                    property.property_flags().read().await?.contains(EPropertyFlags::CPF_Net)
                        && property.offset_internal().read().await? as u64 == offset
                        && property.element_size().read().await? == size,
                    "Unexpected replicated wave field layout"
                );
            }
        }
        let deadline = f64::from(ctx.read::<f32>(actor + timer.deadline).await?);
        let raw_phase = ctx.read::<i32>(actor + timer.phase).await?;
        let wave_pause = timer.pause.read(ctx, actor).await?;
        let replicated_clock = ctx.read::<f64>(self.state + timer.replicated_clock).await?;
        let clock_delta = f64::from(ctx.read::<f32>(self.state + timer.clock_delta).await?);
        let world = self.world_address();
        let clock = |offset| ctx.read::<f64>(world + offset);
        let clocks = &self.bindings.clocks;
        let simulation = clock(clocks.simulation_seconds).await? + clock_delta;
        ensure!(
            simulation.is_finite()
                && simulation >= 0.0
                && replicated_clock > 0.0
                && (simulation - replicated_clock).abs() < 10.0,
            "No fresh synchronized clock"
        );
        let replicated =
            observation(raw_phase, deadline, simulation, timer.previous.filter(|_| same_actor))?;
        let fields = &self.bindings.fields;
        let dilation = f64::from(ctx.read::<f32>(self.settings + fields.time_dilation).await?);
        let character = ctx.read::<u64>(base.controller.address + fields.main_character).await?;
        let character_identity = strong_stamp(ctx, character).await?;
        ensure!(
            ctx.read::<u64>(base.controller.address + base.fields.character).await? == character,
            "Main character and possession disagree"
        );
        let dead = fields.player_dead.read(ctx, character).await?;
        let drone = ctx.read::<u64>(character + fields.building_drone).await?;
        let fpp = ctx.read::<u64>(character + fields.first_person_camera).await?;
        let drone_camera = ctx.read::<u64>(character + fields.drone_camera).await?;
        let first_person_active = fields.camera_active.read(ctx, fpp).await?;
        let drone_active = fields.camera_active.read(ctx, drone_camera).await?;
        let view_mode = match (dead, drone != 0, first_person_active, drone_active) {
            (false, true, false, true) => ViewMode::BuilderDrone,
            (false, false, true, false) => ViewMode::OnFoot,
            _ => ViewMode::Unknown,
        };
        let origin = crate::compass::origin(ctx, world + clocks.world_origin).await?;
        let rebasing = fields.origin_rebasing.read(ctx, self.settings).await?;
        let value = LiveContext {
            player: PlayerContext {
                dead,
                view_mode,
                main_character_name: character_identity.basic.name.clone(),
                main_character_path: path(ctx, character).await?,
                controller_path: path(ctx, base.controller.address).await?,
                first_person_active,
                drone_active,
                drone_present: drone != 0,
            },
            world: WorldState {
                world_path: path(ctx, world).await?,
                persistent_level_path: path(ctx, self.persistent).await?,
                origin,
                origin_rebasing_enabled: rebasing,
                map_coordinates_compatible: origin == [0, 0, 0] && !rebasing,
            },
            clocks: Clocks {
                simulation_seconds: simulation,
                simulation_at_start: simulation,
                audio_seconds: clock(clocks.audio_seconds).await?,
                real_seconds: clock(clocks.real_seconds).await?,
                unpaused_seconds: clock(clocks.unpaused_seconds).await?,
                time_dilation: dilation,
            },
            pause: PauseState {
                paused: Some(menu_open && dilation < 0.001),
                menu_open,
                pauser_present: ctx.read::<u64>(self.settings + fields.pauser_player_state).await?
                    != 0,
                pause_delay_seconds: 0.0,
                game_state_pause_flag: fields.game_paused.read(ctx, self.state).await?,
            },
            wave: WaveObservation {
                replicated: Some(replicated),
                actor_next_time: Some(deadline),
                actor_next_phase: raw_phase,
                actor_paused: wave_pause,
                ..WaveObservation::default()
            },
            window: ReadWindow {
                started_ms,
                completed_ms: SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64,
                atomic: false,
            },
        };
        ensure!(
            ctx.read::<u64>(self.state + timer.state_actor).await? == actor
                && strong_stamp(ctx, actor).await? == allocation
                && f64::from(ctx.read::<f32>(actor + timer.deadline).await?) == deadline
                && ctx.read::<i32>(actor + timer.phase).await? == raw_phase
                && timer.pause.read(ctx, actor).await? == wave_pause
                && ctx.read::<f64>(self.state + timer.replicated_clock).await? == replicated_clock
                && f64::from(ctx.read::<f32>(self.state + timer.clock_delta).await?) == clock_delta
                && ctx.read::<u64>(base.controller.address + fields.main_character).await?
                    == character
                && strong_stamp(ctx, character).await? == character_identity,
            ObservationConflict::Wave
        );
        ensure!(self.menu(process, base).await? == Some(menu_open), ObservationConflict::Wave);
        let timer = self.guest_wave.as_mut().context("Replicated wave layout unavailable")?;
        timer.previous = Some(replicated);
        timer.allocation = Some(allocation);
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replicated_guest_phase_sequence_matches_observed_deadlines() {
        let stable = observation(0, 2400.0, 2399.0, None).unwrap();
        let approaching = observation(1, 2410.0, 2400.0, Some(stable)).unwrap();
        let fadeout = observation(2, 2490.0, 2410.0, Some(approaching)).unwrap();
        let cooling = observation(2, 2490.0, 2430.0, Some(fadeout)).unwrap();
        let growback = observation(3, 3225.0, 2490.0, Some(cooling)).unwrap();
        let next = observation(0, 5625.0, 3225.0, Some(growback)).unwrap();
        assert_eq!(
            [stable.phase, approaching.phase, fadeout.phase, growback.phase, next.phase],
            [Phase::Waiting, Phase::Moving, Phase::Fadeout, Phase::Growback, Phase::Waiting],
        );
        assert_eq!(fadeout.fadeout_duration_seconds, Some(80.0));
        assert_eq!(cooling.fadeout_duration_seconds, Some(80.0));
        assert_eq!(observation(2, 2490.0, 2430.0, None).unwrap().fadeout_duration_seconds, None);
        assert!(observation(4, 2490.0, 2410.0, None).is_err());
    }
}
