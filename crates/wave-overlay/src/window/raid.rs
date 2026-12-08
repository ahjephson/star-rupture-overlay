//! Text for the base attack readiness row in the timer panel.
use starrupture_observation_model::{raid::Status, wave::CountdownFormat};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub label: &'static str,
    pub value: String,
    pub colour: [u8; 3],
}

pub(super) fn row(status: Status, estimate: bool, format: CountdownFormat) -> Row {
    let (label, value, colour) = match status {
        Status::Charging {
            percent,
            seconds,
            paused,
        } => {
            let value = match seconds.filter(|_| estimate) {
                Some(seconds) => {
                    let minutes = seconds.div_ceil(60);
                    if format == CountdownFormat::Hours && minutes >= 60 {
                        format!("{percent}%  ~{}h {}m", minutes / 60, minutes % 60)
                    } else {
                        format!("{percent}%  ~{minutes} min")
                    }
                }
                None => format!("{percent}%"),
            };
            let label = if paused && estimate && seconds.is_some() {
                "Charge paused"
            } else {
                "Monolith charge"
            };
            (label, value, [117, 224, 230])
        }
        Status::Ready => ("Base attack ready", "100%".into(), [255, 189, 87]),
        Status::InProgress => ("Under attack", String::new(), [255, 109, 100]),
        Status::Cooldown => ("Cooldown", String::new(), [117, 224, 230]),
        Status::NoNearbyMonolith => ("No active Monolith nearby", String::new(), [117, 224, 230]),
    };
    Row {
        label,
        value,
        colour,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_remains_visible_with_estimates_enabled() {
        let status = Status::Charging {
            percent: 90,
            seconds: Some(790),
            paused: false,
        };
        let hours = CountdownFormat::Hours;
        assert_eq!(row(status, false, hours).value, "90%");
        assert_eq!(row(status, true, hours).value, "90%  ~14 min");
        let long = Status::Charging {
            percent: 20,
            seconds: Some(5400),
            paused: false,
        };
        assert_eq!(row(long, true, hours).value, "20%  ~1h 30m");
        assert_eq!(row(long, true, CountdownFormat::Minutes).value, "20%  ~90 min");
        let nearly_ready = Status::Charging {
            percent: 99,
            seconds: Some(42),
            paused: false,
        };
        assert_eq!(row(nearly_ready, true, hours).value, "99%  ~1 min");
        let paused = Status::Charging {
            percent: 20,
            seconds: Some(5400),
            paused: true,
        };
        assert_eq!(row(paused, true, hours).label, "Charge paused");
        assert_eq!(row(paused, true, hours).value, row(long, true, hours).value);
        assert_eq!(row(paused, false, hours).value, "20%");
        assert_eq!(row(Status::Ready, true, hours).label, "Base attack ready");
        let active = row(Status::InProgress, true, hours);
        assert_eq!(active.label, "Under attack");
        assert!(active.value.is_empty());
        assert_eq!(active, row(Status::InProgress, false, hours));
        assert_eq!(row(Status::Cooldown, true, hours).label, "Cooldown");
        let inactive = row(Status::NoNearbyMonolith, true, hours);
        assert_eq!(inactive.label, "No active Monolith nearby");
        assert!(inactive.value.is_empty());
        assert_eq!(inactive, row(Status::NoNearbyMonolith, false, hours));
    }
}
