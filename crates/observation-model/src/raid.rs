//! Estimate Monolith readiness from observed charge and elapsed world simulation time.
const READY_CHARGE: f32 = 0.5;
// Baseline measured across the three-minute live capture, in raw charge per simulation second.
const BASELINE_RATE: f64 = 0.000_059;
const RATE_SMOOTHING_SECONDS: f64 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Charging {
        percent: u8,
        seconds: Option<u32>,
    },
    Ready,
    Cooldown,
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

#[derive(Default)]
pub struct Estimate {
    anchor: Option<(u64, f64, f32)>,
    rate: Option<f64>,
}

impl Estimate {
    pub fn update(&mut self, time: f64, monoliths: &[Monolith]) -> Option<Status> {
        if monoliths.iter().any(|m| m.state == 4) {
            *self = Self::default();
            return None;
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
        match self.anchor {
            Some((id, at, previous))
                if id == handle && time >= at && time - at <= 30.0 && charge >= previous =>
            {
                let elapsed = time - at;
                if elapsed >= 8.0 {
                    let change = f64::from(charge - previous);
                    let measured = change / elapsed;
                    self.rate = (0.000_001..=0.01).contains(&measured).then(|| {
                        // Seed near-baseline rates from the capture. A substantially different
                        // initial rate starts from live evidence for that world.
                        let rate = self.rate.unwrap_or_else(|| {
                            if (0.8..=1.2).contains(&(measured / BASELINE_RATE)) {
                                BASELINE_RATE
                            } else {
                                measured
                            }
                        });
                        let weight = elapsed / (RATE_SMOOTHING_SECONDS + elapsed);
                        rate + (measured - rate) * weight
                    });
                    self.anchor = Some((handle, time, charge));
                }
            }
            _ => {
                self.anchor = Some((handle, time, charge));
                self.rate = None;
            }
        }
        let seconds = self.rate.and_then(|rate| {
            let seconds = (f64::from(READY_CHARGE - charge) / rate).ceil();
            (1.0..=86_400.0).contains(&seconds).then_some(seconds as u32)
        });
        Some(Status::Charging {
            percent: (charge / READY_CHARGE * 100.0).floor() as u8,
            seconds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_learned_from_simulation_and_freezes_during_pause() {
        let mut estimate = Estimate::default();
        let charge = |charge| Monolith {
            handle: 1,
            charge,
            state: 2,
        };
        assert_eq!(
            estimate.update(100.0, &[charge(0.4375)]),
            Some(Status::Charging {
                percent: 87,
                seconds: None
            })
        );
        let sample = estimate.update(110.0, &[charge(0.44140625)]);
        assert_eq!(
            sample,
            Some(Status::Charging {
                percent: 88,
                seconds: Some(150)
            })
        );
        for _ in 0..25 {
            assert_eq!(estimate.update(110.0, &[charge(0.44140625)]), sample);
        }
        assert_eq!(
            estimate.update(120.0, &[charge(0.44140625)]),
            Some(Status::Charging {
                percent: 88,
                seconds: None
            })
        );
    }

    #[test]
    fn captured_rate_dampens_short_changes_and_adapts_to_sustained_charging() {
        let mut estimate = Estimate::default();
        let mut monolith = Monolith {
            handle: 1,
            charge: 0.35,
            state: 2,
        };
        let faster_rate = 0.000_065;
        estimate.update(0.0, &[monolith]);
        for step in 1..=7 {
            monolith.charge += (10.0 * faster_rate) as f32;
            estimate.update(f64::from(step) * 10.0, &[monolith]);
            if step == 1 {
                // Ten seconds contributes one seventh of the difference from the baseline.
                let expected = BASELINE_RATE + (faster_rate - BASELINE_RATE) / 7.0;
                assert!((estimate.rate.unwrap() - expected).abs() < 0.000_000_01);
            }
        }
        let rate = estimate.rate.unwrap();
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
        assert_eq!(e.update(2.0, &[m(1, 4, 1.0), m(2, 3, 0.5)]), None);
        assert_eq!(e.update(3.0, &[m(1, 1, 0.0), m(2, 2, 0.01)]), Some(Status::Cooldown));
        assert_eq!(e.update(4.0, &[m(1, 0, 0.0)]), None);
    }
}
