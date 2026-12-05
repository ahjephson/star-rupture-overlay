//! Opt-in live test for the overlay's upstream rail reader.
use super::*;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires a playable world and an aimed rail"]
fn live_rail_target() -> Result<()> {
    let directory = PathBuf::from(std::env::var_os("OVERLAY_RAIL_PROBE").context("Probe cache")?);
    let budget = platform::ReadBudget::new(Arc::new(Default::default()));
    budget.renew(90_000);
    let process = platform::find_game(budget.clone())?;
    smol::block_on(async {
        let base = crate::overlay_stream::load_base(&process, &directory).await?;
        let mut resident = Resident::open(&process, &base, &directory).await?;
        let ctx = resident.context();
        let mut rail = super::rail::Reader::bind(
            &ctx,
            &base,
            &directory,
            resident.world_address(),
            &process.identity,
        )
        .await?;
        let until = Instant::now() + Duration::from_secs(85);
        let mut last_error = None;
        let mut last_status = None;
        let mut started = None;
        let observe_transitions = std::env::var_os("OVERLAY_RAIL_WATCH").is_some();
        println!("Directed rail trace ready");
        while Instant::now() < until {
            budget.renew(90);
            if resident.menu(&process, &base).await.ok().flatten() == Some(false) {
                match rail
                    .sample(
                        &ctx,
                        &base,
                        super::rail::Options {
                            delay: Duration::from_millis(250),
                            show_endpoint_names: true,
                        },
                    )
                    .await
                {
                    Ok(status) if observe_transitions => {
                        if status.is_some() && started.is_none() {
                            started = Some(Instant::now());
                        }
                        if let Some(start) = started {
                            if status != last_status {
                                println!(
                                    "{} ms rail state: {status:?}",
                                    start.elapsed().as_millis()
                                );
                                last_status = status;
                            }
                            if start.elapsed() >= Duration::from_secs(10) {
                                return Ok(());
                            }
                        }
                    }
                    Ok(Some(status)) => {
                        println!("Live rail status: {status:?}");
                        if std::env::var_os("OVERLAY_RAIL_LINKS").is_some() {
                            budget.renew(500);
                            rail.probe_links(&ctx, &base).await?;
                        }
                        return Ok(());
                    }
                    Err(error) if last_error.as_ref() != Some(&error.to_string()) => {
                        println!("Reading withheld: {error:#}");
                        last_error = Some(error.to_string());
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        anyhow::bail!("No aimed rail status was observed during the sample window")
    })
}
