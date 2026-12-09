//! Admit the attack timer after the first Base Core upgrade in this world.
use super::{Resident, RuntimeCache, platform};
use crate::codex::HighestCoreTier;
use anyhow::Result;

#[derive(Default)]
pub(crate) struct Unlock {
    progression: Option<HighestCoreTier>,
    unlocked: bool,
}

impl Resident {
    pub(crate) async fn raid_unlocked(
        &self,
        process: &platform::Process,
        base: &RuntimeCache,
        unlock: &mut Unlock,
    ) -> Result<bool> {
        if unlock.unlocked {
            // The charge read independently verifies the current world and player.
            return Ok(true);
        }
        self.guard(process, base).await?;
        let progression = match unlock.progression.take() {
            Some(progression) => progression,
            None => HighestCoreTier::bind(&self.ctx, self.state).await?,
        };
        let upgraded = progression.upgraded(&self.ctx).await?;
        self.guard(process, base).await?;
        unlock.progression = Some(progression);
        unlock.unlocked = upgraded;
        Ok(upgraded)
    }
}
