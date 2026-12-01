//! Add to Steam (task 3C), after Longshot's game/steam*.rs and update/shortcuts.rs: one non-Steam tile, written into
//! each Steam account's `config/shortcuts.vdf`, that runs the launcher with `--play --profile <id>`. The library as
//! it was before the first change is kept once as `shortcuts.vdf.bak-xmem`.
use anyhow::Result;

use crate::profiles::ProfileId;

pub fn is_added(profile: &ProfileId) -> Result<bool> {
    let _ = profile;
    todo!("3C")
}

pub fn add(profile: &ProfileId) -> Result<()> {
    let _ = profile;
    todo!("3C")
}

pub fn remove(profile: &ProfileId) -> Result<()> {
    let _ = profile;
    todo!("3C")
}
