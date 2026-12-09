//! Verified timer configuration recovered from code near the current save method.
use anyhow::{Context, Result, ensure};
use jmap_dumper::mem::Ctx;
use starrupture_observation_model::observation::TimerConfiguration;

const WARN: u64 = 0x64;
const WINDOW: u64 = 4096;

fn valid(interval: f32, warning: f32) -> bool {
    interval.is_finite()
        && warning.is_finite()
        && interval > 0.0
        && interval <= 86400.0
        && warning > 0.0
        && warning <= interval
}

pub(super) struct Layout {
    interval: u64,
    proofs: Vec<(u64, Vec<u8>)>,
}

fn unique_match(bytes: &[u8], signature: &[Option<u8>]) -> Result<usize> {
    let mut matches = bytes.windows(signature.len()).enumerate().filter(|(_, window)| {
        window
            .iter()
            .zip(signature)
            .all(|(&actual, expected)| expected.is_none_or(|byte| actual == byte))
    });
    let (index, _) = matches.next().context("Timer configuration code unavailable")?;
    ensure!(matches.next().is_none(), "Ambiguous timer configuration code");
    Ok(index)
}

impl Layout {
    pub(super) async fn resolve(
        ctx: &Ctx,
        image: u64,
        timer: &crate::timer_layout::Layout,
    ) -> Result<Self> {
        let interval = timer.fields.interval;
        let remaining = timer.fields.remaining;
        let mut proofs = Vec::new();
        // The save and load methods establish the owner and the private field pair.
        // Check independent warning, comparison, scheduling and configuration paths.
        // Displacements of RIP-relative data and calls can vary with linking.
        let pattern = |bytes: &[u8]| bytes.iter().copied().map(Some).collect::<Vec<_>>();
        let mut warning = pattern(&[0xf3, 0x0f, 0x10, 0x76, 0x64, 0x48, 0x8d, 0x15]);
        warning.extend([None; 4]);
        warning.extend(pattern(&[0x41, 0xb8, 1, 0, 0, 0, 0x48, 0x8d, 0x4c, 0x24, 0x60]));
        let mut threshold = pattern(&[0x0f, 0x2f, 0xb6]);
        threshold.extend(pattern(&(remaining as u32).to_le_bytes()));
        threshold.extend(pattern(&[0x48, 0x8b, 0x7c, 0x24, 0x78, 0x48, 0x8b, 0x5c, 0x24, 0x68]));
        let mut schedule = pattern(&[0xf3, 0x0f, 0x10, 0x86]);
        schedule.extend(pattern(&(interval as u32).to_le_bytes()));
        schedule.extend(pattern(&[0x0f, 0x5a, 0xc0, 0xf2, 0x0f, 0x58, 0x80]));
        schedule.extend([None; 4]);
        schedule.extend(pattern(&[0x48, 0x8b, 0x86]));
        let mut setup = pattern(&[0xf3, 0x0f, 0x11, 0x87]);
        setup.extend(pattern(&(interval as u32).to_le_bytes()));
        setup.extend(pattern(&[0xf3, 0x0f, 0x11, 0x87]));
        setup.extend(pattern(&(remaining as u32).to_le_bytes()));
        setup.extend(pattern(&[0x48, 0x83, 0xc4, 0x68, 0x5f, 0x5b, 0xc3]));
        let recovered = async {
            for (delta, signature) in
                [(-72684, warning), (-72583, threshold), (30445, schedule), (-37635, setup)]
            {
                let expected =
                    timer.save_method.checked_add_signed(delta).context("Timer code range")?;
                let start = expected.checked_sub(WINDOW).context("Timer code range")?;
                ensure!(
                    start >= image && start + 2 * WINDOW - image < 0x20000000,
                    "Timer code outside image"
                );
                let mut bytes = vec![0; (2 * WINDOW) as usize];
                ctx.read_buf(start, &mut bytes).await?;
                let at = unique_match(&bytes, &signature)?;
                proofs.push((start + at as u64, bytes[at..at + signature.len()].to_vec()));
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = recovered {
            // Earlier compiler form, verified in place against the discovered field pair.
            if interval != 0x78 || remaining != 0x7c {
                return Err(error);
            }
            proofs.clear();
            for (rva, expected) in [
                (124077696 + 0x9e, &[0xf3, 0x0f, 0x10, 0x76, 0x64][..]),
                (124077696 + 0x103, &[0x0f, 0x2f, 0x76, 0x7c][..]),
                (124053637, &[0xf3, 0x0f, 0x10, 0x46, 0x78][..]),
                (
                    124010272,
                    &[0x8b, 0x43, 0x3c, 0x89, 0x47, 0x78, 0x8b, 0x47, 0x78, 0x89, 0x47, 0x7c][..],
                ),
            ] {
                let address = image + rva;
                let mut bytes = vec![0; expected.len()];
                ctx.read_buf(address, &mut bytes).await?;
                ensure!(bytes == expected, "Earlier timer instructions differ");
                proofs.push((address, bytes));
            }
        }
        Ok(Self {
            interval,
            proofs,
        })
    }

    pub(super) async fn read(&self, ctx: &Ctx, sub: u64) -> Result<TimerConfiguration> {
        for (address, expected) in &self.proofs {
            let mut code = [0; 32];
            ctx.read_buf(*address, &mut code[..expected.len()]).await?;
            ensure!(code[..expected.len()] == *expected, "Timer configuration proof changed");
        }
        let interval = ctx.read::<f32>(sub + self.interval).await?;
        let warning = ctx.read::<f32>(sub + WARN).await?;
        ensure!(valid(interval, warning), "Invalid configured interval/warning range");
        Ok(TimerConfiguration {
            native_control_flow_verified: true,
            interval_seconds: f64::from(interval),
            warning_duration_seconds: f64::from(warning),
            interval_includes_warning: true,
        })
    }

    pub(super) async fn unchanged(
        &self,
        ctx: &Ctx,
        sub: u64,
        configuration: TimerConfiguration,
    ) -> Result<bool> {
        Ok(f64::from(ctx.read::<f32>(sub + self.interval).await?) == configuration.interval_seconds
            && f64::from(ctx.read::<f32>(sub + WARN).await?)
                == configuration.warning_duration_seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configurations_reject_invalid_ranges() {
        assert!(valid(2400.0, 120.0));
        assert!(valid(1800.0, 120.0));
        assert!(!valid(0.0, 120.0));
        assert!(!valid(60.0, 120.0));
        assert!(!valid(f32::NAN, 120.0));
        assert!(!valid(2400.0, f32::INFINITY));
    }

    #[test]
    fn relocation_requires_a_unique_match() {
        let pattern = [Some(42), None, Some(22)];
        assert_eq!(unique_match(&[1, 0, 42, 15, 22], &pattern).unwrap(), 2);
        assert!(unique_match(&[42, 11, 23], &pattern).is_err());
        assert!(unique_match(&[42, 12, 22, 42, 19, 22], &pattern).is_err());
    }
}
