//! Reflection checks for the fixed-width parts of the rail decoder.
use super::Bindings;
use anyhow::{Result, ensure};

const CONTROLLER: &str = "Chimera.CrPlayerControllerBase";
const SPLINE: &str = "AuActorPlacement.AuSplineConnectionFragment";
const ENTITY: &str = "ChimeraMassCommon.CrMassPersistentEntityID";
const SOCKETS: &str = "Chimera.CrLogisticsSocketsFragment";
const SOCKET: &str = "Chimera.CrLogisticsSocketRuntimeData";
const INVENTORY: &str = "Chimera.CrInventoryFragment";
const CONTAINER: &str = "Chimera.CrItemsStorageContainer";
const SLOT: &str = "Chimera.CrStorageItem";
const NAMES: &str = "Chimera.CrBuildingCustomNameSubsystem";

// A changed offset for a fixed-width decoder requires a new decoder. Controller
// pointer offsets are consumed directly from reflection and can move.
const FIXED: &[((&str, &str, usize), u64)] = &[
    (("ChimeraMassCommon.CrMassActorComponent", "EntityHandle", 8), 200),
    ((SPLINE, "StartEntity", 16), 80),
    ((SPLINE, "EndEntity", 16), 96),
    ((ENTITY, "ID", 4), 0),
    ((ENTITY, "CachedHandle", 8), 8),
    ((SOCKETS, "Sockets", 16), 0),
    ((SOCKET, "ConnectionType", 1), 48),
    ((SOCKET, "ConnectionEntity", 8), 56),
    ((SOCKET, "SocketPairInvisibleConnector", 16), 64),
    (("Chimera.CrCraftingFragment", "SelectedRecipe", 8), 0),
    ((INVENTORY, "MainInventoryContainer", 288), 288),
    ((CONTAINER, "Items", 16), 264),
    ((SLOT, "ItemTypeFilter", 16), 80),
    ((SLOT, "bIsDisabled", 1), 96),
    (("Chimera.CrBuildingParameters", "PlacementData", 8), 0),
];

const TARGET: (&str, &str, usize) = (CONTROLLER, "CurrentBuildingTarget", 8);
const FALLBACK: (&str, &str, usize) = (CONTROLLER, "CurrentDeconstructible", 8);
const CUSTOM_NAMES: (&str, &str, usize) = (NAMES, "CustomNames", 80);

pub(super) fn fields() -> impl Iterator<Item = &'static (&'static str, &'static str, usize)> {
    [&TARGET, &FALLBACK]
        .into_iter()
        .chain(FIXED.iter().map(|(field, _)| field))
        .chain([&CUSTOM_NAMES])
}

pub(super) fn validate(record: &Bindings) -> Result<[u64; 2]> {
    for &((class, field, _), expected) in FIXED {
        ensure!(
            record.offset(class, field).ok() == Some(expected),
            "Rail layout changed: {class}.{field}"
        );
    }
    ensure!(
        record.masks.get(&super::property_key(SLOT, "bIsDisabled")) == Some(&u8::MAX),
        "Storage slot disabled flag layout changed"
    );
    let target = record.offset(CONTROLLER, TARGET.1)?;
    let fallback = record.offset(CONTROLLER, FALLBACK.1)?;
    ensure!(
        target != fallback
            && [target, fallback]
                .into_iter()
                .all(|offset| (8..262144).contains(&offset) && offset.is_multiple_of(8)),
        "Rail target fields invalid"
    );
    Ok([target, fallback])
}

pub(super) fn building_names_valid(record: &Bindings) -> bool {
    record.offset(NAMES, CUSTOM_NAMES.1).ok() == Some(80)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_context::{BINDINGS_VERSION, property_key};
    use crate::{Identity, ObjectStamp};

    #[test]
    fn accepts_moved_target_pointers_and_rejects_changed_decoder_fields() {
        let mut offsets: std::collections::BTreeMap<_, _> = FIXED
            .iter()
            .map(|&((class, name, _), offset)| (property_key(class, name), offset))
            .collect();
        offsets.insert(property_key(CONTROLLER, TARGET.1), 4520);
        offsets.insert(property_key(CONTROLLER, FALLBACK.1), 3560);
        let identity = Identity {
            pid: 42,
            creation_ticks: 1,
            executable: "Synthetic build".into(),
            executable_sha256: "ab".repeat(32),
        };
        let mut record = Bindings {
            version: BINDINGS_VERSION,
            identity,
            world: ObjectStamp {
                address: 65536,
                index: 1,
                class: 131072,
                name: "Synthetic world".into(),
            },
            timer_subsystem: None,
            wave_subsystem: None,
            radiation_subsystem: None,
            zipline_subsystem: None,
            quartz_subsystem: None,
            loading_manager: None,
            core_positions: None,
            building_names: None,
            offsets,
            masks: [(property_key(SLOT, "bIsDisabled"), 255)].into(),
            getters: Default::default(),
        };
        assert_eq!(validate(&record).unwrap(), [4520, 3560]);
        record.offsets.insert(property_key(SOCKET, "ConnectionEntity"), 64);
        assert!(validate(&record).is_err());
    }
}
