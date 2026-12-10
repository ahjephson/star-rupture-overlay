//! Joins authored catalogue rows to the current game's positive visibility evidence.
use starrupture_assets::codex::{Amount, BuildingUnlock, Catalogue, Unlock};
use starrupture_overlay_reader::codex::Progress;
use std::collections::BTreeSet;

const DEVELOPMENT_STATION: &str =
    "/Game/Chimera/Buildings/Interiors/UpgradeStation/BD_UpgradeStation";
const RECYCLER: &str = "/Game/Chimera/Buildings/Interiors/Recycler/BD_Recycler";
const ELEMENTARY_MATERIAL: &str = "/Game/Chimera/Items/I_ElementaryBuildingMaterial";
const IGNITIUM: &str = "/Game/Chimera/Items/I_FireWaveOre";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Production,
    Buildings,
    Interiors,
    Equipment,
    Corporations,
}

impl Tab {
    pub const ALL: [Self; 5] =
        [Self::Production, Self::Buildings, Self::Interiors, Self::Equipment, Self::Corporations];

    pub fn search_enabled(self) -> bool {
        !matches!(self, Self::Corporations | Self::Equipment)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Production => "Production",
            Self::Buildings => "Buildings",
            Self::Interiors => "Interiors",
            Self::Equipment => "Equipment",
            Self::Corporations => "Corporations",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Entry {
    Recipe {
        id: String,
        machine: String,
        locked: bool,
    },
    Item(String),
    Building(String),
    Weapon(String),
    Corporation(String),
}

impl Entry {
    pub(super) fn same_location(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Recipe {
                    id,
                    machine,
                    ..
                },
                Self::Recipe {
                    id: other_id,
                    machine: other_machine,
                    ..
                },
            ) => id == other_id && machine == other_machine,
            _ => self == other,
        }
    }
}

pub(super) struct Row {
    pub key: Entry,
    pub title: String,
    pub summary: String,
    pub icon: Option<String>,
    pub locked: bool,
}

const TRAINING: &str = "/Game/Chimera/Corporations/CD_StartingCorp";
const CORPORATE_TERMINAL_ORDER: [&str; 5] = [
    "FutureCorporation",
    "SelenianCorporation",
    "GriffithsCorporation",
    "MoonCorporation",
    "CleverCorporation",
];

fn building_tab(id: &str) -> Tab {
    if id.starts_with("/Game/Chimera/Buildings/Interiors/") {
        Tab::Interiors
    } else {
        Tab::Buildings
    }
}
fn owned(progress: &Progress, package: &str) -> bool {
    progress
        .owned_equipment
        .iter()
        .any(|class| class == package || class.split_once('.').is_some_and(|(id, _)| id == package))
}

pub(super) fn upgrades_visible(p: &Progress) -> bool {
    p.buildings.contains(DEVELOPMENT_STATION)
}

fn upgrade_rule_visible(p: &Progress, unlock: &BuildingUnlock) -> bool {
    upgrades_visible(p) || !matches!(unlock, BuildingUnlock::Upgrade { .. })
}

pub(super) fn item_visible(c: &Catalogue, p: &Progress, id: &str) -> bool {
    if id == IGNITIUM {
        return p.mined_ignitium;
    }
    c.items.get(id).is_none_or(|item| !item.raw_food || p.picked_up_items.contains(id))
}

fn recycler_locked(p: &Progress, id: &str) -> bool {
    id == ELEMENTARY_MATERIAL && !p.buildings.contains(RECYCLER)
}

fn material_name<'a>(c: &'a Catalogue, p: &Progress, id: &str) -> &'a str {
    if !item_visible(c, p, id) {
        return "Undiscovered material";
    }
    c.items
        .get(id)
        .map(|item| item.name.as_str())
        .or_else(|| c.equipment_material_names.get(id).and_then(|name| name.as_deref()))
        .unwrap_or("Unknown item")
}
fn amounts(c: &Catalogue, p: &Progress, values: &[Amount]) -> String {
    values
        .iter()
        .map(|amount| format!("{} × {}", amount.quantity, material_name(c, p, &amount.item)))
        .collect::<Vec<_>>()
        .join("  ·  ")
}

impl Row {
    fn new(key: Entry, title: &str, summary: String, icon: Option<&str>, locked: bool) -> Self {
        Self {
            key,
            title: title.into(),
            summary,
            icon: icon.map(str::to_owned),
            locked,
        }
    }
}

pub(super) fn reputation_text(value: u32) -> String {
    if value > 10_000 {
        format!("{:.1}K", f64::from(value) / 1000.0)
    } else {
        value.to_string()
    }
}

pub(super) fn corporation_progress(c: &Catalogue, p: &Progress, id: &str) -> Option<(u32, u32)> {
    let corporation = c.corporations.get(id)?;
    let current = p.corporations.get(&corporation.native_name)?;
    let next = corporation.levels.iter().find(|level| level.level == current + 1)?;
    let reputation = p.corporation_reputation.get(&corporation.native_name)?;
    (next.reputation > 0).then_some((*reputation, next.reputation))
}

pub(super) fn corporation_maxed(c: &Catalogue, p: &Progress, id: &str) -> bool {
    c.corporations.get(id).is_some_and(|corporation| {
        p.corporations.get(&corporation.native_name).is_some_and(|current| {
            corporation.levels.iter().map(|level| level.level).max() == Some(*current)
        })
    })
}

fn item_row(c: &Catalogue, p: &Progress, id: &str) -> Option<Row> {
    let item = c.items.get(id).filter(|_| item_visible(c, p, id))?;
    let locked = recycler_locked(p, id);
    Some(Row::new(
        Entry::Item(id.into()),
        &item.name,
        if locked {
            "Unlock the Recycler".into()
        } else {
            item.description.clone().unwrap_or_else(|| "Material".into())
        },
        Some(&item.icon),
        locked,
    ))
}

fn compare_rows(a: &Row, b: &Row) -> std::cmp::Ordering {
    a.locked
        .cmp(&b.locked)
        .then_with(|| a.title.cmp(&b.title))
        .then_with(|| a.summary.cmp(&b.summary))
}

pub(super) fn selection(
    c: &Catalogue,
    p: &Progress,
    tab: Tab,
    query: &str,
    target: Option<&Entry>,
) -> (Vec<Row>, usize) {
    let mut listed = rows(c, p, tab, query);
    let Some(target) = target else {
        return (listed, 0);
    };
    if let Some(index) = listed.iter().position(|row| row.key.same_location(target)) {
        return (listed, index);
    }
    let item_id = match target {
        Entry::Item(id) => Some(id),
        Entry::Recipe {
            id,
            ..
        } => c.recipes.get(id).map(|recipe| &recipe.output.item),
        _ => None,
    };
    if tab == Tab::Production
        && let Some(item_id) = item_id
    {
        if let Some(index) = listed.iter().position(|row| match &row.key {
            Entry::Recipe {
                id,
                ..
            } => c.recipes[id].output.item == *item_id,
            Entry::Item(id) => id == item_id,
            _ => false,
        }) {
            return (listed, index);
        }
        // A linked material can be known before its production recipe becomes visible.
        if let Some(item) = item_row(c, p, item_id) {
            let index = listed.partition_point(|row| compare_rows(row, &item).is_lt());
            listed.insert(index, item);
            return (listed, index);
        }
    }
    (listed, 0)
}

fn recipe_lock(p: &Progress, id: &str, unlock: &Unlock) -> Option<bool> {
    match unlock {
        Unlock::FirstWeaponPurchase {
            weapons,
        } => (weapons.iter().any(|weapon| owned(p, &weapon.id)) && p.recipes.contains(id))
            .then_some(false),
        Unlock::Research {
            ..
        } if p.research.contains(id) => Some(true),
        _ => p.recipes.contains(id).then_some(false),
    }
}

pub(super) fn delivery_locked(c: &Catalogue, p: &Progress, item: &str) -> bool {
    let mut recipes = c.recipes.iter().filter(|(_, recipe)| recipe.output.item == item).peekable();
    // A gathered item can have no recipe. Any available production route unlocks an item.
    recycler_locked(p, item)
        || (recipes.peek().is_some()
            && !recipes.any(|(id, recipe)| {
                recipe_lock(p, id, &recipe.unlock) == Some(false)
                    && recipe.producers.iter().any(|machine| p.buildings.contains(machine))
            }))
}

pub(super) fn delivery_options<'a>(
    c: &Catalogue,
    exports: &'a std::collections::BTreeMap<String, u32>,
) -> Vec<(&'a String, &'a u32)> {
    let mut items: Vec<_> = exports.iter().collect();
    items.sort_by_key(|(item, reputation)| {
        (std::cmp::Reverse(**reputation), c.items[*item].name.as_str())
    });
    items
}

pub(super) fn rows(c: &Catalogue, p: &Progress, tab: Tab, query: &str) -> Vec<Row> {
    let mut result = Vec::new();
    match tab {
        Tab::Production => {
            for (id, recipe) in &c.recipes {
                if !item_visible(c, p, &recipe.output.item) {
                    continue;
                }
                let Some(locked) = recipe_lock(p, id, &recipe.unlock) else {
                    continue;
                };
                let locked = locked || recycler_locked(p, &recipe.output.item);
                // Extraction recipe art depicts the deposit. Show the item you collect.
                let icon = if recipe.inputs.is_empty() {
                    c.items.get(&recipe.output.item).map_or(recipe.icon.as_str(), |item| &item.icon)
                } else {
                    &recipe.icon
                };
                for machine in &recipe.producers {
                    if !p.buildings.contains(machine) {
                        continue;
                    }
                    let Some(building) = c.buildings.get(machine) else {
                        continue;
                    };
                    let inputs = amounts(c, p, &recipe.inputs);
                    result.push(Row::new(
                        Entry::Recipe {
                            id: id.clone(),
                            machine: machine.clone(),
                            locked,
                        },
                        &recipe.name,
                        format!("{}  ·  ×{}  ·  {}", building.name, recipe.output.quantity, inputs),
                        Some(icon),
                        locked,
                    ));
                }
            }
            let recipe_outputs: BTreeSet<_> =
                c.recipes.values().map(|recipe| recipe.output.item.as_str()).collect();
            let mut materials: BTreeSet<&str> = c
                .recipes
                .values()
                .flat_map(|recipe| &recipe.inputs)
                .chain(
                    c.buildings
                        .values()
                        .filter(|building| building.core_progression)
                        .flat_map(|building| &building.materials),
                )
                .chain(c.core_tiers.iter().flat_map(|tier| &tier.materials))
                .map(|amount| amount.item.as_str())
                .collect();
            materials.extend(
                c.items.iter().filter_map(|(id, item)| item.raw_food.then_some(id.as_str())),
            );
            materials.extend([IGNITIUM, ELEMENTARY_MATERIAL]);
            result.extend(
                materials
                    .into_iter()
                    .filter(|id| !recipe_outputs.contains(id))
                    .filter_map(|id| item_row(c, p, id)),
            );
        }
        Tab::Buildings | Tab::Interiors => {
            for (id, building) in &c.buildings {
                if building_tab(id) != tab
                    || (!building.unlocks.is_empty()
                        && !building.unlocks.iter().any(|rule| upgrade_rule_visible(p, rule)))
                {
                    continue;
                }
                let locked = !p.buildings.contains(id);
                let summary = match building.category {
                    0 => "Extractor",
                    1 => "Production machine",
                    2 => "Power",
                    3 => "Structure",
                    4 => "Interior",
                    5 => "Base infrastructure",
                    6 => "Logistics",
                    _ => "Building",
                };
                result.push(Row::new(
                    Entry::Building(id.clone()),
                    &building.name,
                    summary.into(),
                    Some(&building.icon),
                    locked,
                ));
            }
        }
        Tab::Equipment => {
            if p.buildings.contains("/Game/Chimera/Buildings/Interiors/Armory/BD_Armory") {
                for (id, weapon) in c.context.weapon_classes.iter().filter_map(|class| {
                    let (id, _) = class.split_once('.')?;
                    c.weapon_purchases.get_key_value(id)
                }) {
                    let locked = !owned(p, id);
                    let summary = if locked {
                        format!("{} War Bonds", weapon.war_bonds)
                    } else {
                        "Owned".into()
                    };
                    result.push(Row::new(
                        Entry::Weapon(id.clone()),
                        &weapon.name,
                        summary,
                        weapon.icon.as_deref(),
                        locked,
                    ));
                }
            }
        }
        Tab::Corporations => {
            for (id, corporation) in &c.corporations {
                if id == TRAINING {
                    continue;
                }
                let Some(level) = p.corporations.get(&corporation.native_name) else {
                    continue;
                };
                result.push(Row::new(
                    Entry::Corporation(id.clone()),
                    &corporation.name,
                    if corporation_maxed(c, p, id) {
                        "Level max".into()
                    } else {
                        format!("Level {level}")
                    },
                    corporation.icon.as_deref(),
                    false,
                ));
            }
        }
    }
    if tab.search_enabled() && !query.is_empty() {
        let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        result.retain(|row| {
            let title = row.title.to_lowercase();
            terms.iter().all(|term| title.contains(term))
        });
    }
    if tab == Tab::Corporations {
        result.sort_by_key(|row| {
            let Entry::Corporation(id) = &row.key else {
                return CORPORATE_TERMINAL_ORDER.len();
            };
            CORPORATE_TERMINAL_ORDER
                .iter()
                .position(|name| *name == c.corporations[id].native_name)
                .unwrap_or(CORPORATE_TERMINAL_ORDER.len())
        });
    } else if tab != Tab::Equipment {
        result.sort_by(compare_rows);
    }
    result
}

pub(super) struct Tile {
    pub title: String,
    pub status: String,
    pub icon: Option<String>,
    pub locked: bool,
    pub materials: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LevelStatus {
    Unlocked,
    Max,
    Next,
    Locked,
}

impl LevelStatus {
    fn opens_by_default(self) -> bool {
        matches!(self, Self::Next | Self::Max)
    }
}

pub(super) struct Detail {
    pub section: bool,
    pub produced: bool,
    pub warm_icon: bool,
    pub docked: bool,
    pub tiles: Vec<Tile>,
    pub heading: String,
    pub body: String,
    pub icon: Option<String>,
    pub locked: bool,
    pub pin: Option<String>,
    pub link: Option<(Tab, Entry)>,
    pub corporation_level: Option<u32>,
    pub level_status: Option<LevelStatus>,
}

pub(super) fn corporation_level_index(
    details: &[Detail],
    target_level: Option<u32>,
) -> Option<usize> {
    match target_level {
        Some(level) => details
            .iter()
            .position(|row| row.level_status.is_some() && row.corporation_level == Some(level)),
        None => details
            .iter()
            .position(|row| row.level_status.is_some_and(LevelStatus::opens_by_default)),
    }
}

pub(super) fn corporation_level_expanded(
    detail: &Detail,
    target: Option<u32>,
    toggles: &BTreeSet<u32>,
) -> Option<bool> {
    let status = detail.level_status?;
    let level = detail.corporation_level?;
    let expanded_by_default = status.opens_by_default() || target == Some(level);
    Some(expanded_by_default ^ toggles.contains(&level))
}

pub(super) fn details(c: &Catalogue, p: &Progress, row: &Row) -> Vec<Detail> {
    let mut details = Vec::new();
    fn add(details: &mut Vec<Detail>, heading: &str, body: String, icon: Option<&str>) {
        if !body.is_empty() {
            details.push(Detail {
                section: false,
                produced: false,
                warm_icon: false,
                docked: false,
                tiles: Vec::new(),
                heading: heading.into(),
                body,
                icon: icon.map(str::to_owned),
                locked: false,
                pin: None,
                link: None,
                corporation_level: None,
                level_status: None,
            });
        }
    }

    fn section<'a>(details: &'a mut Vec<Detail>, heading: &str) -> &'a mut Detail {
        details.push(Detail {
            section: true,
            produced: false,
            warm_icon: false,
            docked: false,
            tiles: Vec::new(),
            heading: heading.into(),
            body: String::new(),
            icon: None,
            locked: false,
            pin: None,
            link: None,
            corporation_level: None,
            level_status: None,
        });
        details.last_mut().expect("section just added")
    }

    let add_corporation_requirement =
        |details: &mut Vec<Detail>, heading: &str, id: &str, name: &str, level: u32| {
            if id == TRAINING {
                add(details, "Training", format!("Complete training milestone {level}"), None);
                return;
            }
            let corporation = c.corporations.get(id);
            add(
                details,
                heading,
                format!("{name} · Level {level}"),
                corporation.and_then(|corp| corp.icon.as_deref()),
            );
            if corporation.is_some_and(|corp| p.corporations.contains_key(&corp.native_name)) {
                let detail = details.last_mut().expect("requirement just added");
                detail.link = Some((Tab::Corporations, Entry::Corporation(id.into())));
                detail.corporation_level = Some(level);
            }
        };
    let add_materials =
        |details: &mut Vec<Detail>, heading: &str, materials: &[Amount], link_items: bool| {
            for amount in materials {
                let visible = item_visible(c, p, &amount.item);
                add(
                    details,
                    heading,
                    format!("{} × {}", amount.quantity, material_name(c, p, &amount.item)),
                    c.items.get(&amount.item).filter(|_| visible).map(|item| item.icon.as_str()),
                );
                let detail = details.last_mut().unwrap();
                detail.warm_icon = visible;
                detail.locked = !visible || recycler_locked(p, &amount.item);
                if link_items && visible {
                    detail.link = Some((Tab::Production, Entry::Item(amount.item.clone())));
                }
            }
        };
    match &row.key {
        Entry::Recipe {
            id,
            machine,
            locked,
        } => {
            let recipe = &c.recipes[id];
            let building = &c.buildings[machine];
            let mut production = format!("{}  ·  ×{}", building.name, recipe.output.quantity);
            let instant = recipe.base_seconds == 0.0
                && building.crafting.as_ref().is_some_and(|crafting| {
                    !crafting.processor
                        && crafting.loop_seconds == 0.0
                        && crafting.overwrite_seconds <= 0.0
                });
            if !instant {
                let cycle = if recipe.base_seconds > 0.0 {
                    format!("{} s base cycle", recipe.base_seconds)
                } else {
                    "Base cycle unavailable".into()
                };
                production.push_str("  ·  ");
                production.push_str(&cycle);
            }
            if let Some(description) = &c.items[&recipe.output.item].description {
                add(&mut details, "Description", description.clone(), None);
            }
            if !recipe.inputs.is_empty() {
                section(&mut details, "Production inputs");
                add_materials(&mut details, "", &recipe.inputs, true);
            }
            if *locked
                && let Unlock::Research {
                    materials,
                } = &recipe.unlock
            {
                section(&mut details, "Unlock at Recipe Station");
                add_materials(&mut details, "", materials, false);
            }
            add(&mut details, "Produced in", production, Some(&building.icon));
            let machine_row = details.last_mut().unwrap();
            machine_row.docked = true;
            machine_row.link = Some((building_tab(machine), Entry::Building(machine.clone())));
        }
        Entry::Item(id) => {
            if recycler_locked(p, id) {
                add(&mut details, "Unlock requirement", "Unlock the Recycler.".into(), None);
                return details;
            }
            let item = &c.items[id];
            if let Some(description) = &item.description {
                add(&mut details, "Description", description.clone(), None);
            }
            section(&mut details, "Production recipes");
            let section_index = details.len();
            for production in rows(c, p, Tab::Production, "") {
                if let Entry::Recipe {
                    id: recipe,
                    ..
                } = &production.key
                    && c.recipes[recipe].output.item == *id
                {
                    add(&mut details, "", production.summary, production.icon.as_deref());
                    let detail = details.last_mut().unwrap();
                    detail.locked = production.locked;
                    detail.warm_icon = true;
                    detail.link = Some((Tab::Production, production.key));
                }
            }
            if details.len() == section_index {
                add(&mut details, "", "No production recipes are visible.".into(), None);
            }
        }
        Entry::Building(id) => {
            let building = &c.buildings[id];
            if !building.materials.is_empty() || building.add_platform || building.add_pillar {
                section(&mut details, "Construction");
                add_materials(&mut details, "", &building.materials, building.core_progression);
            }
            if building.add_platform || building.add_pillar {
                add(
                    &mut details,
                    "Placement",
                    "Additional foundation costs may apply.".into(),
                    None,
                );
            }
            let mut unlocks =
                building.unlocks.iter().filter(|rule| upgrade_rule_visible(p, rule)).peekable();
            if unlocks.peek().is_some() {
                section(&mut details, "Unlock requirements");
            }
            for unlock in unlocks {
                match unlock {
                    BuildingUnlock::Corporation {
                        id,
                        name,
                        level,
                        ..
                    } => {
                        add_corporation_requirement(
                            &mut details,
                            "Corporation unlock",
                            id,
                            name,
                            *level,
                        );
                    }
                    BuildingUnlock::Upgrade {
                        offers,
                        tasks,
                        materials,
                        ..
                    } => {
                        for offer in offers {
                            add_corporation_requirement(
                                &mut details,
                                "Upgrade unlock",
                                &offer.id,
                                &offer.name,
                                offer.level,
                            );
                        }
                        add_materials(&mut details, "Upgrade materials", materials, false);
                        for task in tasks {
                            add(&mut details, "Upgrade requirement", task.text.clone(), None);
                        }
                    }
                    BuildingUnlock::Tutorial {
                        ..
                    } => {
                        add(
                            &mut details,
                            "Unlock",
                            "Complete the corresponding tutorial objective.".into(),
                            None,
                        );
                    }
                }
            }
            if building.core_progression {
                section(&mut details, "Base Core levels");
                let highest = super::pins::highest_core_tier(c, p);
                for tier in &c.core_tiers {
                    let index = tier.source_index;
                    let status = match highest {
                        _ if index == 0 => "Base level",
                        Some(highest) if index <= highest => "Unlocked",
                        Some(highest) if index == highest + 1 => "Next unlock",
                        Some(_) => "Locked",
                        None => "Unlock status unavailable",
                    };
                    section(&mut details, &format!("Level {} · {status}", index + 1));
                    add(
                        &mut details,
                        "",
                        format!("{} cooling capacity", tier.cooling),
                        Some(&building.icon),
                    );
                    details.last_mut().unwrap().locked = status == "Locked";
                    if index > 0
                        && highest.is_some_and(|level| index <= level + 1)
                        && !tier.materials.is_empty()
                    {
                        details.last_mut().unwrap().pin = Some(format!("core-tier:{index}"));
                        add_materials(&mut details, "", &tier.materials, true);
                    }
                }
            }
            if !row.locked
                && let Some(crafting) = &building.crafting
            {
                let first = details.len();
                section(&mut details, "Produced items");
                details[first].produced = true;
                let mut produced = rows(c, p, Tab::Production, "")
                    .into_iter()
                    .filter_map(|row| match &row.key {
                        Entry::Recipe {
                            id: recipe,
                            machine,
                            ..
                        } if machine == id => Some((recipe.clone(), row)),
                        _ => None,
                    })
                    .collect::<std::collections::BTreeMap<_, _>>();
                for production in crafting.recipe_order.iter().filter_map(|id| produced.remove(id))
                {
                    add(&mut details, "", production.title, production.icon.as_deref());
                    let detail = details.last_mut().unwrap();
                    detail.locked = production.locked;
                    detail.produced = true;
                    detail.warm_icon = true;
                    detail.link = Some((Tab::Production, production.key));
                }
                if details.len() == first + 1 {
                    details.pop();
                }
            }
        }
        Entry::Weapon(id) => {
            let weapon = &c.weapon_purchases[id];
            if let Some(description) = &weapon.description {
                add(&mut details, "Description", description.clone(), None);
            }
            if row.locked {
                add(
                    &mut details,
                    "First purchase",
                    format!("{} War Bonds at the Equipment Upgrade Station", weapon.war_bonds),
                    None,
                );
            } else {
                let ammo = &c.items[&weapon.ammo];
                section(&mut details, "Ammunition");
                add(&mut details, "", ammo.name.clone(), Some(&ammo.icon));
                if !weapon.equip_materials.is_empty() {
                    section(&mut details, "Weapon equip materials");
                    add_materials(&mut details, "", &weapon.equip_materials, false);
                }
                let mut slots = std::collections::BTreeMap::<_, Vec<Tile>>::new();
                let mut upgrades: Vec<_> = weapon
                    .mods
                    .iter()
                    .filter(|(_, m)| {
                        !m.hidden_slot && (m.registered_for_unlock || m.default_for_weapon)
                    })
                    .collect();
                upgrades.sort_by_key(|(id, upgrade)| {
                    (
                        upgrade.sort_priority,
                        !upgrade.default_for_weapon,
                        c.context.weapon_mod_assets.iter().position(|source| source == *id),
                    )
                });
                for (_, upgrade) in upgrades {
                    let purchased = upgrade.default_for_weapon
                        || upgrade.provider.as_ref().is_some_and(|provider| owned(p, provider));
                    let status = if upgrade.default_for_weapon {
                        "Standard".into()
                    } else if purchased {
                        "Owned".into()
                    } else {
                        format!("{} War Bonds", upgrade.war_bonds)
                    };
                    slots.entry(upgrade.slot.as_str()).or_default().push(Tile {
                        title: upgrade.name.clone(),
                        status,
                        locked: !purchased,
                        icon: upgrade.icon.clone(),
                        materials: amounts(c, p, &upgrade.equip_materials),
                    });
                }
                let mut slots: Vec<_> = slots.into_iter().collect();
                slots.sort_by_key(|(slot, _)| {
                    weapon.slot_order.iter().position(|value| value == slot).unwrap_or(usize::MAX)
                });
                for (slot, tiles) in slots {
                    let title = match slot.rsplit('.').next().unwrap_or(slot) {
                        "Front" => "Barrel",
                        "Mag" => "Magazine",
                        other => other,
                    };
                    section(&mut details, title);
                    let mut tiles = tiles.into_iter();
                    loop {
                        let row: Vec<_> = tiles.by_ref().take(3).collect();
                        if row.is_empty() {
                            break;
                        }
                        details.push(Detail {
                            section: false,
                            produced: false,
                            warm_icon: false,
                            docked: false,
                            tiles: row,
                            heading: String::new(),
                            body: String::new(),
                            icon: None,
                            locked: false,
                            pin: None,
                            link: None,
                            corporation_level: None,
                            level_status: None,
                        });
                    }
                }
            }
        }
        Entry::Corporation(id) => {
            let corporation = &c.corporations[id];
            let Some(&current) = p.corporations.get(&corporation.native_name) else {
                return details;
            };
            if let Some(description) = &corporation.description {
                add(&mut details, "Description", description.clone(), None);
            }
            let maxed = corporation_maxed(c, p, id);
            for level in &corporation.levels {
                let status = if maxed && level.level == current {
                    LevelStatus::Max
                } else if level.level <= current {
                    LevelStatus::Unlocked
                } else if level.level == current.saturating_add(1) {
                    LevelStatus::Next
                } else {
                    LevelStatus::Locked
                };
                let heading = section(&mut details, &format!("Level {}", level.level));
                heading.level_status = Some(status);
                heading.corporation_level = Some(level.level);
                add(
                    &mut details,
                    "",
                    format!("{} reputation", reputation_text(level.reputation)),
                    None,
                );
                if status == LevelStatus::Next
                    && let Some(exports) = corporation.exports.get(&current)
                    && !exports.is_empty()
                {
                    let remaining = corporation_progress(c, p, id)
                        .map(|(reputation, target)| target.saturating_sub(reputation));
                    if remaining.is_some_and(|value| value > 0) {
                        details.last_mut().unwrap().pin =
                            Some(format!("delivery:{}:{id}", level.level));
                    }
                    section(&mut details, "Delivery options");
                    for (item_id, reputation) in delivery_options(c, exports) {
                        let visible = item_visible(c, p, item_id);
                        let item = &c.items[item_id];
                        let mut gain = format!("{} reputation each", reputation_text(*reputation));
                        if let Some(remaining) = remaining.filter(|value| *value > 0) {
                            let count = remaining.div_ceil(*reputation);
                            gain.push_str(&format!(" · {count} to reach Level {}", level.level));
                        }
                        add(
                            &mut details,
                            &gain,
                            material_name(c, p, item_id).into(),
                            visible.then_some(item.icon.as_str()),
                        );
                        let detail = details.last_mut().unwrap();
                        detail.warm_icon = visible;
                        detail.locked = !visible || delivery_locked(c, p, item_id);
                        detail.link =
                            visible.then(|| (Tab::Production, Entry::Item(item_id.clone())));
                    }
                    section(&mut details, "Rewards");
                }
                for (key, building) in &c.buildings {
                    if building.unlocks.iter().any(|rule| match rule {
                        BuildingUnlock::Corporation {
                            id: who,
                            level: at,
                            ..
                        } => who == id && *at == level.level,
                        BuildingUnlock::Upgrade {
                            offers,
                            ..
                        } => {
                            upgrades_visible(p)
                                && offers.iter().any(|o| o.id == *id && o.level == level.level)
                        }
                        BuildingUnlock::Tutorial {
                            ..
                        } => false,
                    }) {
                        let heading = if p.buildings.contains(key) {
                            "Unlocked building"
                        } else {
                            "Building reward"
                        };
                        add(&mut details, heading, building.name.clone(), Some(&building.icon));
                        let detail = details.last_mut().unwrap();
                        detail.locked = !p.buildings.contains(key);
                        detail.link = Some((building_tab(key), Entry::Building(key.clone())));
                    }
                }
                add_materials(&mut details, "Item reward", &level.items, false);
                for feature in &level.features {
                    add(&mut details, "Feature reward", feature.clone(), None);
                }
                if level.inventory_slots != 0 {
                    add(
                        &mut details,
                        "Inventory reward",
                        format!("+{} slots", level.inventory_slots),
                        None,
                    );
                }
            }
        }
    }
    details
}

#[cfg(test)]
mod tests {
    use super::*;
    use starrupture_assets::codex::{
        Building, Item, NativeContext, Recipe, WeaponMod, WeaponPurchase,
    };
    use starrupture_observation_model::codex::Defaults;
    use std::collections::{BTreeMap, BTreeSet};

    fn fixture() -> (Catalogue, Progress) {
        let recipe = |machine: &str, unlock| Recipe {
            name: "Heat Resistant Sheet".into(),
            output: Amount {
                item: "sheet".into(),
                quantity: 4,
            },
            inputs: vec![Amount {
                item: "sheet".into(),
                quantity: 1,
            }],
            producers: vec![machine.into()],
            base_seconds: 4.0,
            icon: String::new(),
            unlock,
        };
        let building = |name: &str| Building {
            name: name.into(),
            icon: String::new(),
            category: 0,
            materials: vec![],
            add_platform: false,
            add_pillar: false,
            unlocks: vec![],
            core_progression: false,
            crafting: None,
        };
        let c = Catalogue {
            version: starrupture_assets::codex::CATALOGUE_VERSION,
            drill_recipe_outputs: Default::default(),
            lock_icon: None,
            context: NativeContext {
                version: 2,
                game_hash: String::new(),
                state_class: String::new(),
                keeper_class: String::new(),
                buildings: vec![],
                weapon_classes: vec![],
                weapon_mod_assets: vec![],
                core_asset: String::new(),
                defaults: Defaults {
                    add_platform: false,
                    add_pillar: false,
                    recipe_seconds: 4.0,
                    crafting_loop_seconds: 0.0,
                    overwrite_recipe_seconds: 0.0,
                    use_crafting_processor: false,
                },
            },
            items: BTreeMap::from([(
                "sheet".into(),
                Item {
                    raw_food: false,
                    name: "Sheet".into(),
                    description: Some("A sample item".into()),
                    icon: String::new(),
                },
            )]),
            buildings: BTreeMap::from([
                ("v1".into(), building("Furnace")),
                ("v2".into(), building("Furnace v2")),
            ]),
            recipes: BTreeMap::from([
                (
                    "base".into(),
                    recipe(
                        "v1",
                        Unlock::Research {
                            materials: vec![],
                        },
                    ),
                ),
                ("faster".into(), recipe("v2", Unlock::Building)),
                ("alternative".into(), recipe("v2", Unlock::Building)),
                ("hidden".into(), recipe("v2", Unlock::Default)),
            ]),
            core_tiers: vec![],
            corporations: BTreeMap::new(),
            weapon_purchases: BTreeMap::new(),
            war_bond_currency: None,
            equipment_material_names: BTreeMap::new(),
            excluded: BTreeMap::new(),
        };
        let progress = Progress {
            buildings: BTreeSet::from(["v1".into(), DEVELOPMENT_STATION.into()]),
            picked_up_items: BTreeSet::new(),
            mined_ignitium: false,
            recipes: BTreeSet::from(["faster".into(), "alternative".into()]),
            research: BTreeSet::from(["base".into()]),
            upgrade_submissions: BTreeMap::new(),
            corporation_reputation: BTreeMap::new(),
            owned_equipment: BTreeSet::new(),
            corporations: BTreeMap::new(),
            cores: Vec::new(),
            highest_unlocked_core_tier: None,
        };
        (c, progress)
    }

    #[test]
    fn discovery_rules_gate_search_and_direct_item_links() {
        let (mut catalogue, mut progress) = fixture();
        let food = "/Game/Chimera/Items/I_TestFood";
        for (id, name, raw_food) in [
            (food, "Example food", true),
            (IGNITIUM, "Ignitium", false),
            (ELEMENTARY_MATERIAL, "Elementary Building Material", false),
        ] {
            catalogue.items.insert(
                id.into(),
                Item {
                    name: name.into(),
                    description: None,
                    icon: "example".into(),
                    raw_food,
                },
            );
        }
        for (query, id) in [("Example food", food), ("Ignitium", IGNITIUM)] {
            assert!(rows(&catalogue, &progress, Tab::Production, query).is_empty());
            let (listed, _) = selection(
                &catalogue,
                &progress,
                Tab::Production,
                query,
                Some(&Entry::Item(id.into())),
            );
            assert!(listed.is_empty());
        }
        assert!(
            rows(&catalogue, &progress, Tab::Production, "Elementary Building Material")[0].locked
        );
        progress.picked_up_items.insert(food.into());
        progress.mined_ignitium = true;
        progress.buildings.insert(RECYCLER.into());
        for query in ["Example food", "Ignitium", "Elementary Building Material"] {
            let rows = rows(&catalogue, &progress, Tab::Production, query);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].locked);
        }
    }

    #[test]
    fn building_upgrade_requires_development_station() {
        let (mut catalogue, mut progress) = fixture();
        catalogue.buildings.get_mut("v2").unwrap().unlocks.push(BuildingUnlock::Upgrade {
            id: "upgrade".into(),
            recipe: "recipe".into(),
            offers: Vec::new(),
            tasks: Vec::new(),
            materials: Vec::new(),
        });
        progress.buildings.remove(DEVELOPMENT_STATION);
        assert!(
            !rows(&catalogue, &progress, Tab::Buildings, "")
                .iter()
                .any(|row| row.key == Entry::Building("v2".into()))
        );
        assert!(super::super::pins::card(&catalogue, &progress, "upgrade:v2".into()).is_none());
        progress.buildings.insert(DEVELOPMENT_STATION.into());
        assert!(
            rows(&catalogue, &progress, Tab::Buildings, "")
                .iter()
                .any(|row| row.key == Entry::Building("v2".into()))
        );
    }

    #[test]
    fn corporation_level_headings_follow_live_progress() {
        use starrupture_assets::codex::{Corporation, CorporationLevel};

        let (mut catalogue, mut progress) = fixture();
        let id = "/Game/Chimera/Corporations/Test";
        let native_name = "Example";
        catalogue.corporations.insert(
            id.into(),
            Corporation {
                name: "Training Corporation".into(),
                native_name: native_name.into(),
                icon: None,
                description: None,
                exports: BTreeMap::new(),
                levels: (1..=6)
                    .map(|level| CorporationLevel {
                        level,
                        reputation: level * 1000,
                        items: Vec::new(),
                        inventory_slots: 0,
                        features: Vec::new(),
                    })
                    .collect(),
            },
        );
        progress.corporations.insert(native_name.into(), 2);
        let row = rows(&catalogue, &progress, Tab::Corporations, "nonmatching search").remove(0);
        let headings = |progress: &Progress| {
            details(&catalogue, progress, &row)
                .into_iter()
                .filter(|detail| detail.section)
                .map(|detail| (detail.heading, detail.level_status))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            headings(&progress),
            [
                ("Level 1".into(), Some(LevelStatus::Unlocked)),
                ("Level 2".into(), Some(LevelStatus::Unlocked)),
                ("Level 3".into(), Some(LevelStatus::Next)),
                ("Level 4".into(), Some(LevelStatus::Locked)),
                ("Level 5".into(), Some(LevelStatus::Locked)),
                ("Level 6".into(), Some(LevelStatus::Locked)),
            ]
        );

        progress.corporations.insert(native_name.into(), 3);
        assert_eq!(
            headings(&progress)[2..4],
            [
                ("Level 3".into(), Some(LevelStatus::Unlocked)),
                ("Level 4".into(), Some(LevelStatus::Next)),
            ]
        );

        let levels = details(&catalogue, &progress, &row);
        let toggles = BTreeSet::from([4, 5]);
        for heading in levels.iter().filter(|row| row.level_status.is_some()) {
            let level = heading.corporation_level.unwrap();
            assert_eq!(
                corporation_level_expanded(heading, None, &BTreeSet::new()),
                Some(level == 4)
            );
            assert_eq!(
                corporation_level_expanded(heading, Some(6), &toggles),
                Some(matches!(level, 5 | 6))
            );
        }
        for (target, expected) in [(None, "Level 4"), (Some(6), "Level 6")] {
            let index = corporation_level_index(&levels, target).unwrap();
            assert_eq!(levels[index].heading, expected);
        }

        assert!(!corporation_maxed(&catalogue, &progress, id));
        progress.corporations.insert(native_name.into(), 6);
        assert!(corporation_maxed(&catalogue, &progress, id));
        assert_eq!(rows(&catalogue, &progress, Tab::Corporations, "")[0].summary, "Level max");
        let levels = details(&catalogue, &progress, &row);
        let index = corporation_level_index(&levels, None).unwrap();
        assert_eq!(levels[index].corporation_level, Some(6));
        assert_eq!(levels[index].level_status, Some(LevelStatus::Max));
        for heading in levels.iter().filter(|row| row.level_status.is_some()) {
            let max = heading.corporation_level == Some(6);
            assert_eq!(corporation_level_expanded(heading, None, &BTreeSet::new()), Some(max));
            assert_eq!(
                corporation_level_expanded(heading, None, &BTreeSet::from([6])),
                Some(false)
            );
        }

        progress.corporations.insert(native_name.into(), 2);
        progress.corporation_reputation.insert(native_name.into(), 2476);
        catalogue.corporations.get_mut(id).unwrap().exports = BTreeMap::from([
            (2, BTreeMap::from([("sheet".into(), 50)])),
            (3, BTreeMap::from([("sheet".into(), 200)])),
        ]);
        assert_eq!(corporation_progress(&catalogue, &progress, id), Some((2476, 3000)));
        let next = details(&catalogue, &progress, &row);
        let deliveries: Vec<_> =
            next.iter().filter(|detail| detail.heading.contains("reputation each")).collect();
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].heading, "50 reputation each · 11 to reach Level 3");
        assert!(deliveries[0].locked);
        let pin = next.iter().find_map(|row| row.pin.clone()).unwrap();
        assert_eq!(pin, format!("delivery:3:{id}"));
        assert!(starrupture_observation_model::recipe::valid_card(&pin));
        let card = super::super::pins::card(&catalogue, &progress, pin.clone()).unwrap();
        assert_eq!(card.materials[0].amount.quantity, 11);
        assert!(card.materials[0].locked);
        assert!(card.materials[0].submitted.is_none());
        assert!(!super::super::pins::delivery_complete(&catalogue, &progress, &pin));
        assert!(
            matches!(&deliveries[0].link, Some((Tab::Production, Entry::Item(id))) if id == "sheet")
        );

        progress.buildings.insert("v2".into());
        let delivery = details(&catalogue, &progress, &row);
        assert!(
            !delivery.iter().find(|row| row.heading.contains("reputation each")).unwrap().locked
        );
        assert!(!delivery_locked(&catalogue, &progress, "gathered-item"));

        progress.corporation_reputation.insert(native_name.into(), 2900);
        let card = super::super::pins::card(&catalogue, &progress, pin.clone()).unwrap();
        assert_eq!(card.materials[0].amount.quantity, 2);
        assert!(!card.materials[0].locked);

        progress.corporation_reputation.insert(native_name.into(), 3000);
        assert!(super::super::pins::delivery_complete(&catalogue, &progress, &pin));
        assert!(super::super::pins::card(&catalogue, &progress, pin.clone()).is_none());

        progress.corporations.insert(native_name.into(), 3);
        progress.corporation_reputation.clear();
        assert!(super::super::pins::delivery_complete(&catalogue, &progress, &pin));

        progress.corporations.clear();
        assert!(!corporation_maxed(&catalogue, &progress, id));
        assert!(details(&catalogue, &progress, &row).is_empty());
    }

    #[test]
    fn base_core_shows_one_building_and_gates_shared_level_costs() {
        use starrupture_assets::codex::CoreTier;
        use starrupture_overlay_reader::codex::Core;

        let (mut catalogue, mut progress) = fixture();
        let building = catalogue.buildings.get_mut("v1").unwrap();
        building.name = "Base Core".into();
        building.core_progression = true;
        catalogue.core_tiers = [1000, 2500, 4000, 6000]
            .into_iter()
            .enumerate()
            .map(|(index, cooling)| CoreTier {
                source_index: index as u32,
                materials: vec![Amount {
                    item: "sheet".into(),
                    quantity: index as u32 * 5,
                }],
                cooling,
            })
            .collect();
        progress.cores = [12, 24, 36]
            .map(|id| Core {
                id,
                tier_index: u32::from(id == 36),
                capacity: if id == 36 {
                    2500
                } else {
                    1000
                },
                submitted: None,
            })
            .to_vec();
        progress.highest_unlocked_core_tier = Some(1);

        let rows = rows(&catalogue, &progress, Tab::Buildings, "base core");
        assert_eq!(rows.len(), 1);
        let details = details(&catalogue, &progress, &rows[0]);
        assert_eq!(
            details
                .iter()
                .filter(|row| row.section)
                .map(|row| row.heading.as_str())
                .collect::<Vec<_>>(),
            [
                "Base Core levels",
                "Level 1 · Base level",
                "Level 2 · Unlocked",
                "Level 3 · Next unlock",
                "Level 4 · Locked"
            ]
        );
        assert!(!details.iter().any(|row| row.heading.starts_with("Placed core")));
        assert_eq!(details.iter().filter(|row| row.body == "10 × Sheet").count(), 1);
        assert!(details.iter().filter(|row| matches!(row.body.as_str(), "5 × Sheet" | "10 × Sheet"))
            .all(|row| matches!(&row.link, Some((Tab::Production, Entry::Item(id))) if id == "sheet")));
        assert!(details.iter().any(|row| row.pin.as_deref() == Some("core-tier:1")));
        assert!(!details.iter().any(|row| row.body == "15 × Sheet"));
        assert_eq!(
            super::super::pins::card(&catalogue, &progress, "core:12:1".into()).unwrap().locked,
            Some(false)
        );
        assert_eq!(
            super::super::pins::card(&catalogue, &progress, "core:36:2".into()).unwrap().locked,
            Some(true)
        );
    }

    #[test]
    fn production_search_matches_names_without_matching_inputs_or_producers() {
        let (mut catalogue, progress) = fixture();
        catalogue.buildings.get_mut("v1").unwrap().name = "Compounder".into();
        catalogue.items.insert(
            "calcium".into(),
            Item {
                raw_food: false,
                name: "Calcium Powder".into(),
                description: None,
                icon: String::new(),
            },
        );

        let recipe = catalogue.recipes.get_mut("base").unwrap();
        recipe.name = "Aerogel".into();
        recipe.inputs.push(Amount {
            item: "calcium".into(),
            quantity: 4,
        });

        let results = rows(&catalogue, &progress, Tab::Production, "  cAlC powder  ");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Calcium Powder");
        assert!(rows(&catalogue, &progress, Tab::Production, "Compounder").is_empty());
        assert!(rows(&catalogue, &progress, Tab::Production, "aerogel calc").is_empty());

        let results = rows(&catalogue, &progress, Tab::Production, "aero");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Aerogel");
        assert!(results[0].summary.contains("Compounder"));
        assert!(results[0].summary.contains("Calcium Powder"));
        let buildings = rows(&catalogue, &progress, Tab::Buildings, "Compounder");
        assert_eq!(buildings.len(), 1);
        assert_eq!(buildings[0].title, "Compounder");
    }

    #[test]
    fn exact_recipe_variants_respect_building_version_and_research() {
        let (c, mut progress) = fixture();
        let search = |p: &Progress| rows(&c, p, Tab::Production, "heat sheet");
        let initial = search(&progress);
        assert_eq!(initial.len(), 1);
        assert!(initial[0].locked);
        progress.buildings.insert("v2".into());
        let revealed = search(&progress);
        assert_eq!(revealed.len(), 3);
        assert_eq!(revealed.iter().filter(|row| row.locked).count(), 1);
        assert!(
            revealed
                .iter()
                .any(|row| matches!(&row.key, Entry::Recipe { id, .. } if id == "faster"))
        );
        assert!(
            revealed
                .iter()
                .any(|row| matches!(&row.key, Entry::Recipe { id, .. } if id == "alternative"))
        );
    }

    #[test]
    fn base_cycle_label_uses_the_producers_crafting_configuration() {
        use starrupture_assets::codex::Crafting;

        let (mut catalogue, mut progress) = fixture();
        let id = "/Game/Chimera/Buildings/Interiors/Example/BD_Example";
        let mut station = catalogue.buildings.remove("v1").unwrap();
        station.name = "Example Station".into();
        catalogue.buildings.insert(id.into(), station);
        catalogue.recipes.get_mut("base").unwrap().producers = vec![id.into()];
        progress.buildings = BTreeSet::from([id.into()]);

        for (processor, base, overwrite, expected) in [
            (false, 0.0, -1.0, "Example Station  ·  ×4"),
            (true, 0.0, -1.0, "Example Station  ·  ×4  ·  Base cycle unavailable"),
            (false, 0.0, 5.0, "Example Station  ·  ×4  ·  Base cycle unavailable"),
            (false, 4.0, -1.0, "Example Station  ·  ×4  ·  4 s base cycle"),
        ] {
            catalogue.buildings.get_mut(id).unwrap().crafting = Some(Crafting {
                collection: None,
                recipe_order: Vec::new(),
                loop_seconds: 0.0,
                overwrite_seconds: overwrite,
                processor,
            });
            catalogue.recipes.get_mut("base").unwrap().base_seconds = base;
            let recipe = rows(&catalogue, &progress, Tab::Production, "").remove(0);
            let detail = details(&catalogue, &progress, &recipe);
            let producer = detail.last().unwrap();
            assert_eq!(producer.body, expected);
            assert!(producer.docked);
            assert!(
                matches!(&producer.link, Some((Tab::Interiors, Entry::Building(link))) if link == id)
            );
        }
    }

    #[test]
    fn production_scrolls_description_and_inputs_above_the_linked_machine() {
        let (catalogue, progress) = fixture();
        let row = rows(&catalogue, &progress, Tab::Production, "").remove(0);
        let view = details(&catalogue, &progress, &row);
        assert_eq!(view.first().unwrap().heading, "Description");
        assert_eq!(view[1].heading, "Production inputs");
        assert!(matches!(&view[2].link, Some((Tab::Production, Entry::Item(id))) if id == "sheet"));
        let machine = view.last().unwrap();
        assert!(machine.docked);
        assert!(matches!(&machine.link, Some((Tab::Buildings, Entry::Building(id))) if id == "v1"));
    }

    #[test]
    fn item_links_select_the_existing_recipe_and_history_keeps_its_variant() {
        let (catalogue, mut progress) = fixture();
        progress.buildings.insert("v2".into());
        let target = Entry::Item("sheet".into());
        let (listed, selected) =
            selection(&catalogue, &progress, Tab::Production, "", Some(&target));
        assert_eq!(listed.len(), 3);
        let entry = listed[selected].key.clone();
        assert!(matches!(&entry, Entry::Recipe { id, .. } if id != "base"));
        assert!(listed[selected].summary.starts_with("Furnace v2"));

        let target = Entry::Recipe {
            id: "base".into(),
            machine: "v1".into(),
            locked: true,
        };
        progress.research.remove("base");
        progress.recipes.insert("base".into());
        let (listed, selected) =
            selection(&catalogue, &progress, Tab::Production, "", Some(&target));
        assert_eq!(listed.len(), 3);
        assert!(!listed[selected].locked);
        assert!(listed[selected].key.same_location(&target));
        assert!(listed[selected].summary.starts_with("Furnace  ·"));
    }

    #[test]
    fn meteor_heart_is_searchable_and_base_core_links_to_its_normal_row() {
        use starrupture_assets::codex::Item;

        let (mut catalogue, progress) = fixture();
        let meteor = "/Game/Chimera/Items/I_MeteorCore";
        catalogue.items.insert(
            meteor.into(),
            Item {
                raw_food: false,
                name: "Meteor Heart".into(),
                description: Some("Molten Core of a Meteor.".into()),
                icon: "meteor-icon".into(),
            },
        );
        let core = catalogue.buildings.get_mut("v1").unwrap();
        core.core_progression = true;
        core.materials.push(Amount {
            item: meteor.into(),
            quantity: 1,
        });
        let building = rows(&catalogue, &progress, Tab::Buildings, "Furnace").remove(0);
        let source = details(&catalogue, &progress, &building);
        let (_, target) = source.iter().find_map(|detail| detail.link.as_ref()).unwrap();
        let (listed, selected) =
            selection(&catalogue, &progress, Tab::Production, "meteor heart", Some(target));
        assert_eq!(listed.len(), 1);
        let row = &listed[selected];
        assert!(matches!(&row.key, Entry::Item(id) if id == meteor));
        assert_eq!(row.summary, "Molten Core of a Meteor.");
        assert_eq!(row.icon.as_deref(), Some("meteor-icon"));
        assert!(super::super::pins::key(&catalogue, &progress, &row.key).is_none());
    }

    #[test]
    fn linked_item_shows_each_visible_recipe_and_works_without_any() {
        let (catalogue, mut progress) = fixture();
        let item = item_row(&catalogue, &progress, "sheet").unwrap();
        progress.buildings.insert("v2".into());
        let links = details(&catalogue, &progress, &item);
        assert_eq!(links.iter().filter(|detail| detail.link.is_some()).count(), 3);
        assert_eq!(links.iter().filter(|detail| detail.locked).count(), 1);
        progress.recipes.clear();
        progress.research.clear();
        let no_recipes = details(&catalogue, &progress, &item);
        assert_eq!(no_recipes[0].body, "A sample item");
        assert_eq!(no_recipes[2].body, "No production recipes are visible.");
    }

    #[test]
    fn produced_item_rows_keep_authored_order_even_when_unlocked_out_of_order() {
        let (mut catalogue, mut progress) = fixture();
        let later = catalogue.recipes.get_mut("faster").unwrap();
        later.producers = vec!["v1".into()];
        later.name = "A later recipe".into();
        catalogue.buildings.get_mut("v1").unwrap().crafting =
            Some(starrupture_assets::codex::Crafting {
                collection: None,
                recipe_order: vec!["base".into(), "faster".into()],
                loop_seconds: 4.0,
                overwrite_seconds: 0.0,
                processor: true,
            });
        let building = rows(&catalogue, &progress, Tab::Buildings, "Furnace").remove(0);
        let entries = |progress: &Progress| {
            details(&catalogue, progress, &building)
                .into_iter()
                .filter(|row| row.produced && !row.section)
                .map(|row| {
                    assert!(row.heading.is_empty());
                    let Some((
                        Tab::Production,
                        Entry::Recipe {
                            id,
                            ..
                        },
                    )) = row.link
                    else {
                        panic!("Produced item missing its recipe link");
                    };
                    (id, row.locked)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(entries(&progress), [("base".into(), true), ("faster".into(), false)]);
        progress.research.remove("base");
        progress.recipes.insert("base".into());
        assert_eq!(entries(&progress), [("base".into(), false), ("faster".into(), false)]);
    }

    #[test]
    fn corporations_follow_terminal_order_and_training_has_no_corporation_link() {
        use starrupture_assets::codex::Corporation;

        let (mut catalogue, mut progress) = fixture();
        for (id, native_name) in [
            ("future", "FutureCorporation"),
            ("clever", "CleverCorporation"),
            (TRAINING, "StartingCorporation"),
        ] {
            catalogue.corporations.insert(
                id.into(),
                Corporation {
                    name: id.into(),
                    native_name: native_name.into(),
                    icon: None,
                    description: None,
                    levels: Vec::new(),
                    exports: BTreeMap::new(),
                },
            );
            progress.corporations.insert(native_name.into(), 1);
        }
        let listed = rows(&catalogue, &progress, Tab::Corporations, "");
        assert_eq!(
            listed.iter().map(|row| row.title.as_str()).collect::<Vec<_>>(),
            ["future", "clever"]
        );
        let building = catalogue.buildings.get_mut("v1").unwrap();
        building.unlocks = [TRAINING, "future"]
            .into_iter()
            .map(|id| BuildingUnlock::Corporation {
                id: id.into(),
                name: id.into(),
                level: 2,
                collection: None,
            })
            .collect();
        let building = rows(&catalogue, &progress, Tab::Buildings, "Furnace").remove(0);
        let view = details(&catalogue, &progress, &building);
        let training = view.iter().find(|row| row.heading == "Training").unwrap();
        assert_eq!(training.body, "Complete training milestone 2");
        assert!(training.link.is_none());
        let corporation = view.iter().find(|row| row.heading == "Corporation unlock").unwrap();
        assert!(
            matches!(&corporation.link, Some((Tab::Corporations, Entry::Corporation(id))) if id == "future")
        );
        assert_eq!(corporation.corporation_level, Some(2));
    }

    #[test]
    fn extracted_raw_material_cannot_be_pinned() {
        let (mut catalogue, progress) = fixture();
        catalogue.recipes.get_mut("base").unwrap().inputs.clear();
        let entry = |id: &str| Entry::Recipe {
            id: id.into(),
            machine: "v1".into(),
            locked: false,
        };
        assert!(super::super::pins::key(&catalogue, &progress, &entry("base")).is_none());
        assert!(super::super::pins::card(&catalogue, &progress, "base".into()).is_none());
        assert!(super::super::pins::key(&catalogue, &progress, &entry("faster")).is_some());
    }

    #[test]
    fn extraction_rows_use_the_inventory_icon_and_crafting_keeps_recipe_art() {
        let (mut c, mut p) = fixture();
        c.items.get_mut("sheet").unwrap().icon = "inventory-icon".into();
        let extraction = c.recipes.get_mut("base").unwrap();
        extraction.inputs.clear();
        extraction.icon = "deposit-icon".into();
        c.recipes.get_mut("faster").unwrap().icon = "crafting-variant-icon".into();
        p.buildings.insert("v2".into());

        let production = rows(&c, &p, Tab::Production, "");
        let icon_for = |recipe: &str| {
            production
                .iter()
                .find(|row| matches!(&row.key, Entry::Recipe { id, .. } if id == recipe))
                .and_then(|row| row.icon.as_deref())
        };
        assert_eq!(icon_for("base"), Some("inventory-icon"));
        assert_eq!(icon_for("faster"), Some("crafting-variant-icon"));
    }

    #[test]
    fn building_upgrade_pins_use_the_exact_recipe_submissions() {
        let (mut catalogue, mut progress) = fixture();
        catalogue.buildings.get_mut("v2").unwrap().unlocks.push(BuildingUnlock::Upgrade {
            id: "upgrade".into(),
            recipe: "upgrade-recipe".into(),
            offers: vec![],
            tasks: vec![],
            materials: vec![
                Amount {
                    item: "sheet".into(),
                    quantity: 10,
                },
                Amount {
                    item: "data".into(),
                    quantity: 800,
                },
                Amount {
                    item: "quartz".into(),
                    quantity: 5,
                },
            ],
        });
        progress
            .upgrade_submissions
            .insert("upgrade-recipe".into(), vec![("data".into(), 800), ("sheet".into(), 0)]);
        progress.upgrade_submissions.insert("other-recipe".into(), vec![("quartz".into(), 5)]);

        let card = super::super::pins::card(&catalogue, &progress, "upgrade:v2".into()).unwrap();
        let submitted: Vec<_> = card.materials.iter().map(|item| item.submitted).collect();
        assert_eq!(submitted, [Some(0), Some(800), None]);
    }

    #[test]
    fn equipment_materials_outside_the_item_map_do_not_crash_selection() {
        let (mut c, mut p) = fixture();
        c.equipment_material_names.insert("gear".into(), Some("Gear".into()));
        let materials = vec![Amount {
            item: "gear".into(),
            quantity: 2,
        }];
        c.weapon_purchases.insert(
            "weapon".into(),
            WeaponPurchase {
                icon: None,
                description: None,
                name: "Test weapon".into(),
                ammo: "sheet".into(),
                war_bonds: 0,
                equip_materials: materials.clone(),
                slot_order: vec!["Weapon.Mag".into()],
                mods: BTreeMap::from([(
                    "mod".into(),
                    WeaponMod {
                        icon: Some("icon".into()),
                        name: "Magazine".into(),
                        slot: "Weapon.Mag".into(),
                        sort_priority: 0,
                        war_bonds: 20,
                        equip_materials: materials,
                        default_for_weapon: false,
                        registered_for_unlock: true,
                        hidden_slot: false,
                        provider: None,
                    },
                )]),
            },
        );
        p.buildings.insert("/Game/Chimera/Buildings/Interiors/Armory/BD_Armory".into());
        c.context.weapon_classes.push("weapon.Weapon_C".into());
        p.owned_equipment.insert("weapon".into());
        let row = rows(&c, &p, Tab::Equipment, "nonmatching search").remove(0);
        let view = details(&c, &p, &row);
        assert!(view.iter().any(|row| row.body == "2 × Gear"));
        assert!(view.iter().any(|row| row.section && row.heading == "Magazine"));
        let tile = view.iter().flat_map(|row| &row.tiles).next().unwrap();
        assert_eq!(tile.icon.as_deref(), Some("icon"));
        assert_eq!(tile.materials, "2 × Gear");
        assert!(tile.locked);
    }
}
