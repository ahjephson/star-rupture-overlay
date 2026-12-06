//! Text for the raid readiness row in the timer panel.
use starrupture_observation_model::raid::Status;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub label: &'static str,
    pub value: String,
    pub colour: [u8; 3],
}

pub(super) fn row(status: Status, estimate: bool) -> Row {
    let (label, value, colour) = match status {
        Status::Charging {
            percent,
            seconds,
        } => {
            let value = match seconds.filter(|_| estimate) {
                Some(seconds) if seconds < 60 => format!("{percent}%  ~{seconds}s"),
                Some(seconds) => format!("{percent}%  ~{}m", seconds.div_ceil(60)),
                None => format!("{percent}%"),
            };
            ("Monolith charge", value, [117, 224, 230])
        }
        Status::Ready => ("Raid ready", "100%".into(), [255, 189, 87]),
        Status::Cooldown => ("Cooldown", String::new(), [117, 224, 230]),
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
        };
        assert_eq!(row(status, false).value, "90%");
        assert_eq!(row(status, true).value, "90%  ~14m");
        assert_eq!(row(Status::Ready, true).label, "Raid ready");
        assert_eq!(row(Status::Cooldown, true).label, "Cooldown");
    }
}
