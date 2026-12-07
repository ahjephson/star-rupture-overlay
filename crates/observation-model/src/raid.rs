//! Estimate Monolith readiness from observed charge and elapsed world simulation time.
const READY_CHARGE: f32 = 0.5;
// Baseline measured across the three-minute live capture, in raw charge per simulation second.
const BASELINE_RATE: f64 = 0.000_059;
const RATE_WINDOW_SECONDS: f64 = 60.0;
const RATE_SMOOTHING_SECONDS: f64 = 120.0;
const CHARGE_PAUSE_SECONDS: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Charging {
        percent: u8,
        seconds: Option<u32>,
        paused: bool,
    },
    Ready,
    InProgress,
    Cooldown,
    NoNearbyMonolith,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub status: Status,
    pub observed_ms: u64,
}

impl Sample {
    pub fn valid(self, now: u64) -> bool {
        self.observed_ms <= now
            && now - self.observed_ms <= 5000
            && match self.status {
                Status::Charging {
                    percent,
                    seconds,
                    ..
                } => percent < 100 && seconds.is_none_or(|s| (1..=86_400).contains(&s)),
                _ => true,
            }
    }
}

#[derive(Clone, Copy)]
pub struct Monolith {
    pub handle: u64,
    pub charge: f32,
    pub state: u32,
}

struct ChargeTrend {
    handle: u64,
    last_time: f64,
    last_charge: f32,
    last_gain: f64,
    window: (f64, f32),
    rate: f64,
}

impl ChargeTrend {
    fn new(handle: u64, time: f64, charge: f32, rate: f64) -> Self {
        Self {
            handle,
            last_time: time,
            last_charge: charge,
            last_gain: time,
            window: (time, charge),
            rate,
        }
    }

    fn paused(&self, time: f64) -> bool {
        time - self.last_gain >= CHARGE_PAUSE_SECONDS
    }

    fn observe(&mut self, time: f64, charge: f32) {
        if time - self.last_time > 30.0 {
            // Keep the same Monolith's rate across a read gap and start a fresh window.
            *self = Self::new(self.handle, time, charge, self.rate);
            return;
        }
        if charge > self.last_charge {
            if self.paused(self.last_time) {
                // Growback can resume charging unevenly. Refit only after a full window.
                self.window = (time, charge);
            }
            self.last_gain = time;
        }
        let (start, initial) = self.window;
        let elapsed = time - start;
        if self.paused(time) {
            self.window = (time, charge);
        } else if elapsed >= RATE_WINDOW_SECONDS {
            let measured = f64::from(charge - initial) / elapsed;
            if (0.000_001..=0.01).contains(&measured) {
                let measured = measured.clamp(self.rate * 0.8, self.rate * 1.2);
                let weight = elapsed / (RATE_SMOOTHING_SECONDS + elapsed);
                self.rate += (measured - self.rate) * weight;
            }
            self.window = (time, charge);
        }
        self.last_time = time;
        self.last_charge = charge;
    }
}

#[derive(Default)]
pub struct Estimate {
    trend: Option<ChargeTrend>,
}

impl Estimate {
    pub fn update(&mut self, time: f64, monoliths: &[Monolith]) -> Option<Status> {
        if monoliths.is_empty() {
            *self = Self::default();
            return Some(Status::NoNearbyMonolith);
        }
        if monoliths.iter().any(|m| m.state == 4) {
            *self = Self::default();
            return Some(Status::InProgress);
        }
        let charging = monoliths
            .iter()
            .filter(|m| matches!(m.state, 2 | 3))
            .max_by(|a, b| a.charge.total_cmp(&b.charge).then_with(|| a.handle.cmp(&b.handle)));
        if charging.is_some_and(|m| m.charge >= READY_CHARGE) {
            *self = Self::default();
            return Some(Status::Ready);
        }
        if monoliths.iter().any(|m| m.state == 1) {
            *self = Self::default();
            return Some(Status::Cooldown);
        }
        let Some(selected) = charging else {
            *self = Self::default();
            return None;
        };
        let Monolith {
            handle,
            charge,
            ..
        } = *selected;
        let trend = match self.trend.take() {
            Some(mut trend)
                if trend.handle == handle
                    && time >= trend.last_time
                    && charge >= trend.last_charge =>
            {
                trend.observe(time, charge);
                trend
            }
            _ => ChargeTrend::new(handle, time, charge, BASELINE_RATE),
        };
        let remaining = (f64::from(READY_CHARGE - charge) / trend.rate).ceil();
        let seconds = (1.0..=86_400.0).contains(&remaining).then_some(remaining as u32);
        let paused = trend.paused(time);
        self.trend = Some(trend);
        Some(Status::Charging {
            percent: (charge / READY_CHARGE * 100.0).floor() as u8,
            seconds,
            paused,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_initial_estimate_freezes_when_the_game_is_paused() {
        let mut estimate = Estimate::default();
        let monolith = Monolith {
            handle: 1,
            charge: 0.4375,
            state: 2,
        };
        for _ in 0..25 {
            assert_eq!(
                estimate.update(100.0, &[monolith]),
                Some(Status::Charging {
                    percent: 87,
                    seconds: Some(1060),
                    paused: false
                })
            );
        }
    }

    #[test]
    fn charge_stall_holds_the_estimate_and_a_slow_restart_cannot_jump_it() {
        let mut estimate = Estimate::default();
        let mut monolith = Monolith {
            handle: 1,
            charge: 0.215,
            state: 2,
        };
        let initial = estimate.update(0.0, &[monolith]);
        let Some(Status::Charging {
            seconds: Some(before),
            ..
        }) = initial
        else {
            panic!("Initial estimate unavailable");
        };
        for time in 1..=40 {
            let status = estimate.update(f64::from(time), &[monolith]);
            assert_eq!(
                status,
                Some(Status::Charging {
                    percent: 43,
                    seconds: Some(before),
                    paused: time >= 8,
                })
            );
        }

        // The first 20 seconds of Growback charge much more slowly than the usual rate.
        for time in 41..=101 {
            monolith.charge += if time < 61 {
                0.000_010
            } else {
                0.000_059
            };
            let status = estimate.update(f64::from(time), &[monolith]);
            assert!(
                matches!(status, Some(Status::Charging { seconds: Some(seconds), paused: false, .. })
                if seconds <= before + 320)
            );
            if time < 101 {
                assert_eq!(estimate.trend.as_ref().unwrap().rate, BASELINE_RATE);
            }
        }
        let rate = estimate.trend.as_ref().unwrap().rate;
        assert!(rate < BASELINE_RATE && rate > BASELINE_RATE * 0.93);
    }

    #[test]
    fn a_sustained_faster_rate_is_adopted_gradually() {
        let mut estimate = Estimate::default();
        let mut monolith = Monolith {
            handle: 1,
            charge: 0.35,
            state: 2,
        };
        let faster_rate = 0.000_065;
        estimate.update(0.0, &[monolith]);
        for step in 1..=18 {
            monolith.charge += (10.0 * faster_rate) as f32;
            estimate.update(f64::from(step) * 10.0, &[monolith]);
            let rate = estimate.trend.as_ref().unwrap().rate;
            if step < 6 {
                assert_eq!(rate, BASELINE_RATE);
            } else if step == 6 {
                let expected = BASELINE_RATE + (faster_rate - BASELINE_RATE) / 3.0;
                assert!((rate - expected).abs() < 0.000_000_01);
            }
        }
        let rate = estimate.trend.as_ref().unwrap().rate;
        assert!(rate > (BASELINE_RATE + faster_rate) / 2.0 && rate < faster_rate);
    }

    #[test]
    fn ready_attack_and_cooldown_override_the_estimate() {
        let mut e = Estimate::default();
        let m = |handle, state, charge| Monolith {
            handle,
            state,
            charge,
        };
        assert_eq!(e.update(1.0, &[m(1, 3, 0.5)]), Some(Status::Ready));
        assert_eq!(e.update(2.0, &[m(1, 4, 1.0), m(2, 3, 0.5)]), Some(Status::InProgress));
        assert_eq!(e.update(3.0, &[m(1, 1, 0.0), m(2, 2, 0.01)]), Some(Status::Cooldown));
        assert_eq!(e.update(4.0, &[m(1, 0, 0.0)]), None);
    }
}
