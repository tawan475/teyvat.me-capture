// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! The world's chests (`gi_chests`), recognised by shape: the gadgets an
//! entity-appear names, the notify that a chest was opened, and the scene
//! the player entered.
//!
//! Like everything this library reads, the three messages' command ids and
//! their own field numbers are reshuffled by every game version, so neither
//! is named here: each is told apart by its shape. The entities inside an
//! entity-appear are the game's long-stable entity layout (an entity's type
//! at field 1 and id at 2, its motion at 4 with the position at 4.1, a
//! gadget's details at 13: gadget id 1, group 2, config 3, state 6), read
//! like the items inside an item list.
//!
//! These matchers only find candidates: which gadgets are real chests (the
//! game data's allow-list) and whether an opening names one seen this login
//! is the caller's to settle (`teyvatme_core`'s chest state). They run on
//! every message, so each refuses without allocating: the walk over the
//! wire bytes copies nothing until a message has passed.
//!
//! Proven on the 7.2 packet logs (7.2 command ids: the entity-appear 4469,
//! the opening notify 22094, the scene enter 27748): run over every decoded
//! message, see the scout and builder reports of run map-p2.

use serde::{Deserialize, Serialize};

/// `ProtEntityType::PROT_ENTITY_GADGET`, an entity's type at field 1.
const ENTITY_GADGET: u64 = 4;

/// The highest entity type believed (`ProtEntityType` runs to the
/// twenties); an entry with a larger number at field 1 is not an entity.
const MAX_ENTITY_TYPE: u64 = 64;

/// An entity's fields (`SceneEntityInfo`).
const ENTITY_TYPE_FIELD: u32 = 1;
const ENTITY_ID_FIELD: u32 = 2;
const ENTITY_MOTION_FIELD: u32 = 4;
const ENTITY_GADGET_FIELD: u32 = 13;
/// `MotionInfo.pos`, a `Vector` of three floats (fields 1-3).
const MOTION_POS_FIELD: u32 = 1;
/// `SceneGadgetInfo`'s fields.
const GADGET_ID_FIELD: u32 = 1;
const GADGET_GROUP_FIELD: u32 = 2;
const GADGET_CONFIG_FIELD: u32 = 3;
/// The entity a gadget belongs to: for an item dropped on the ground, the
/// chest (or monster) it came from.
const GADGET_OWNER_FIELD: u32 = 4;
const GADGET_STATE_FIELD: u32 = 6;
/// An item lying on the ground (`SceneGadgetInfo.trifle_item`, 7.2: 67),
/// holding the `Item` at its field 1.
const GADGET_TRIFLE_FIELD: u32 = 67;
const TRIFLE_ITEM_FIELD: u32 = 1;
/// `Item`'s fields: the item id, and the material (its count at 1) or the
/// equipment (one piece).
const ITEM_ID_FIELD: u32 = 1;
const ITEM_MATERIAL_FIELD: u32 = 5;
const MATERIAL_COUNT_FIELD: u32 = 1;
/// The appear type of things dropped into the world (`VisionType` 12): the
/// only entity-appear whose items are read as drops.
const APPEAR_DROP: u64 = 12;

/// The most items an item hint lists; more is some other message.
const MAX_HINT_ITEMS: usize = 64;
/// A count an item hint or a drop may carry.
const ITEM_COUNTS: std::ops::RangeInclusive<u64> = 1..=1_000_000;
/// Item ids (materials 6 digits, equipment 5): positive, below 2^31.
const ITEM_IDS: std::ops::Range<u64> = 1..(1 << 31);

/// Group ids run 9 digits (a scene's block of groups, 7.2: 133001005 and
/// the like) and stay below 2^31.
pub const GROUP_IDS: std::ops::Range<u64> = 100_000_000..(1 << 31);

/// Scene ids: 3 (Teyvat), 5-11, 101-, dungeons and domains up to five
/// digits (7.2: 51195).
pub const SCENE_IDS: std::ops::RangeInclusive<u64> = 1..=99_999;

/// One gadget an entity-appear named.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GadgetSighting {
    /// The entity id it appeared as (what its drops name as their owner).
    pub entity: u32,
    pub gadget: u32,
    pub group: u32,
    pub config: u32,
    /// The gadget's state (absent on the wire: 0).
    pub state: u32,
    /// x, y (height), z in game units (a missing coordinate is 0).
    pub position: [f32; 3],
}

/// An item that appeared on the ground, dropped by an entity (a chest, a
/// monster): what a chest's opening left lying around.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropSighting {
    /// The dropped item's own entity id (it may appear more than once).
    pub entity: u32,
    /// The entity that dropped it.
    pub owner: u32,
    pub item: u32,
    /// The material's count; 1 for a piece of equipment.
    pub count: u32,
}

/// What an entity-appear names: gadgets with their group and config, and,
/// in an appear of dropped things, the items on the ground with their
/// owner.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntityAppear {
    pub gadgets: Vec<GadgetSighting>,
    pub drops: Vec<DropSighting>,
    /// The packet header's `sent_ms` when the caller read it
    /// ([`header_sent_ms`]); the matcher leaves it `None`.
    #[serde(default)]
    pub sent_ms: Option<u64>,
}

/// An item hint (`ItemAddHintNotify`): the items the server credited and
/// why (`reason`, an `ActionReason`; which one is "opened a chest" is the
/// game data's to say per version).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemHint {
    pub reason: u32,
    /// `(item id, count)` in the message's order.
    pub items: Vec<(u32, u32)>,
    /// The packet header's `sent_ms` when the caller read it.
    #[serde(default)]
    pub sent_ms: Option<u64>,
}

/// An opening notify's three numbers: the group id (the one in
/// [`GROUP_IDS`]) and the other two with their field numbers, smaller value
/// first. Which of those is the config and which the scene the caller
/// learns from the data (the scene field holds the scene the player last
/// entered): see [`matches_chest_opening`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChestOpening {
    pub group: u32,
    /// `(field number, value)` of the other two fields, smaller value first.
    pub others: [(u32, u32); 2],
    /// The packet header's `sent_ms` (the server's clock) when the caller
    /// read it ([`header_sent_ms`]); the matcher leaves it `None`.
    #[serde(default)]
    pub sent_ms: Option<u64>,
}

/// A gadget state notify *candidate* (`GadgetStateNotify`): the one large
/// number of a tiny message of numbers, taken as an entity id, and the
/// message's other numbers. See [`matches_gadget_state`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GadgetState {
    pub entity: u32,
    /// The field number that held the entity id.
    pub entity_field: u32,
    /// `(field number, value)` of the other fields, in wire order; only the
    /// first [`Self::count`] are set.
    pub others: [(u32, u32); 2],
    pub count: u8,
    /// The packet header's `sent_ms` when the caller read it
    /// ([`header_sent_ms`]); the matcher leaves it `None`.
    #[serde(default)]
    pub sent_ms: Option<u64>,
}

impl GadgetState {
    /// The other fields that are set.
    pub fn others(&self) -> &[(u32, u32)] {
        &self.others[..usize::from(self.count).min(2)]
    }
}

/// Entity ids carry their type in the top bits: far above any state, flag
/// or scene number.
const ENTITY_IDS: std::ops::RangeInclusive<u64> = (1 << 24)..=(u32::MAX as u64);

/// The numbers beside the entity id in a gadget state notify: a gadget's
/// state (0, 101-103, 201-204, 301, 901-903 in the 7.2 logs) or a flag.
const GADGET_STATES: std::ops::Range<u64> = 0..1000;

/// `PacketHead.sent_ms`, the server's send time in unix milliseconds.
const HEAD_SENT_MS_FIELD: u32 = 6;

/// The `sent_ms` of a command's packet header (`GameCommand::proto_header`,
/// a `PacketHead`), or `None` when it has none (or is malformed). Read only
/// for a message a chest matcher claimed, so it costs nothing elsewhere.
pub fn header_sent_ms(header: &[u8]) -> Option<u64> {
    let mut found = None;
    for field in Fields::of(header) {
        if let (HEAD_SENT_MS_FIELD, Field::Varint(value)) = field.ok()? {
            found = Some(value);
        }
    }
    found.filter(|ms| *ms > 0)
}

const WIRE_VARINT: u32 = 0;
const WIRE_FIXED64: u32 = 1;
const WIRE_LENGTH_DELIMITED: u32 = 2;
const WIRE_FIXED32: u32 = 5;

/// One field, borrowed from the message bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Field<'a> {
    Varint(u64),
    Fixed64,
    Fixed32(u32),
    Bytes(&'a [u8]),
}

/// A walk over a message's top-level fields that copies nothing. It yields
/// `Err` once and stops at the first malformed field (or a group: none of
/// these messages has one), so a caller refuses the whole message.
struct Fields<'a> {
    bytes: &'a [u8],
    at: usize,
    failed: bool,
}

impl<'a> Fields<'a> {
    fn of(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            failed: false,
        }
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for i in 0..10 {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            if i == 9 && byte & 0x7f > 1 {
                return None;
            }
            value |= u64::from(byte & 0x7f) << (i * 7);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn field(&mut self) -> Option<(u32, Field<'a>)> {
        let tag = u32::try_from(self.varint()?).ok()?;
        let (number, wire) = (tag >> 3, tag & 7);
        if number == 0 {
            return None;
        }
        let value = match wire {
            WIRE_VARINT => Field::Varint(self.varint()?),
            WIRE_FIXED64 => {
                self.take(8)?;
                Field::Fixed64
            }
            WIRE_LENGTH_DELIMITED => {
                let len = u32::try_from(self.varint()?).ok()?;
                Field::Bytes(self.take(len as usize)?)
            }
            WIRE_FIXED32 => Field::Fixed32(u32::from_le_bytes(self.take(4)?.try_into().ok()?)),
            _ => return None,
        };
        Some((number, value))
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u32, Field<'a>), ()>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.at >= self.bytes.len() {
            return None;
        }
        match self.field() {
            Some(field) => Some(Ok(field)),
            None => {
                self.failed = true;
                Some(Err(()))
            }
        }
    }
}

/// A gadget's details (`SceneGadgetInfo`) as far as the chests read them.
#[derive(Clone, Copy, Default)]
struct Details {
    id: u64,
    group: u64,
    config: u64,
    state: u64,
    owner: u64,
    /// `(item id, count)` of the item it is, lying on the ground.
    item: Option<(u64, u64)>,
}

/// A gadget's details, or `None` when malformed.
fn gadget(bytes: &[u8]) -> Option<Details> {
    let mut out = Details::default();
    for field in Fields::of(bytes) {
        match field.ok()? {
            (GADGET_ID_FIELD, Field::Varint(v)) => out.id = v,
            (GADGET_GROUP_FIELD, Field::Varint(v)) => out.group = v,
            (GADGET_CONFIG_FIELD, Field::Varint(v)) => out.config = v,
            (GADGET_STATE_FIELD, Field::Varint(v)) => out.state = v,
            (GADGET_OWNER_FIELD, Field::Varint(v)) => out.owner = v,
            (GADGET_TRIFLE_FIELD, Field::Bytes(b)) => out.item = trifle_item(b),
            _ => {}
        }
    }
    Some(out)
}

/// The item a ground item holds (`trifle_item.item`): its id and count (a
/// material's count, 1 for equipment), or `None` when it holds none.
fn trifle_item(bytes: &[u8]) -> Option<(u64, u64)> {
    let mut item = None;
    for field in Fields::of(bytes) {
        if let (TRIFLE_ITEM_FIELD, Field::Bytes(b)) = field.ok()? {
            item = Some(b);
        }
    }
    let (mut id, mut count) = (0, 1);
    for field in Fields::of(item?) {
        match field.ok()? {
            (ITEM_ID_FIELD, Field::Varint(v)) => id = v,
            (ITEM_MATERIAL_FIELD, Field::Bytes(material)) => {
                for field in Fields::of(material) {
                    if let (MATERIAL_COUNT_FIELD, Field::Varint(v)) = field.ok()? {
                        count = v;
                    }
                }
            }
            _ => {}
        }
    }
    (ITEM_IDS.contains(&id) && ITEM_COUNTS.contains(&count)).then_some((id, count))
}

/// The position in an entity's motion (`MotionInfo.pos`): three floats,
/// each 0 when absent; `None` when the motion holds none or is malformed.
fn position(motion: &[u8]) -> Option<[f32; 3]> {
    let mut pos = None;
    for field in Fields::of(motion) {
        if let (MOTION_POS_FIELD, Field::Bytes(vector)) = field.ok()? {
            pos = Some(vector);
        }
    }
    let mut out = [0f32; 3];
    for field in Fields::of(pos?) {
        if let (n @ 1..=3, Field::Fixed32(bits)) = field.ok()? {
            out[n as usize - 1] = f32::from_bits(bits);
        }
    }
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// What one entry of an entity list is to the chests.
enum Entity {
    /// A gadget with its group, config and position.
    Gadget(GadgetSighting),
    /// An item lying on the ground, with the entity that dropped it.
    Drop(DropSighting),
    /// Any other entity.
    Other,
}

/// One entry of an entity list, or `None` when it is no entity (no type and
/// id at fields 1 and 2, or malformed).
fn entity(bytes: &[u8]) -> Option<Entity> {
    let (mut kind, mut id) = (None, None);
    let (mut motion, mut details) = (None, None);
    for field in Fields::of(bytes) {
        match field.ok()? {
            (ENTITY_TYPE_FIELD, Field::Varint(v)) => kind = Some(v),
            (ENTITY_ID_FIELD, Field::Varint(v)) => id = Some(v),
            (ENTITY_MOTION_FIELD, Field::Bytes(b)) => motion = Some(b),
            (ENTITY_GADGET_FIELD, Field::Bytes(b)) => details = Some(b),
            _ => {}
        }
    }
    let kind = kind.filter(|kind| *kind <= MAX_ENTITY_TYPE)?;
    let id = id.filter(|id| *id > 0)?;
    let (Ok(entity), true) = (u32::try_from(id), kind == ENTITY_GADGET) else {
        return Some(Entity::Other);
    };
    let Some(details) = details.and_then(gadget).filter(|d| d.id > 0) else {
        return Some(Entity::Other);
    };
    if let (Some((item, count)), Ok(owner)) = (details.item, u32::try_from(details.owner))
        && owner > 0
    {
        return Some(Entity::Drop(DropSighting {
            entity,
            owner,
            item: item as u32,
            count: count as u32,
        }));
    }
    let (Ok(gadget), Ok(group), Ok(config), Ok(state)) = (
        u32::try_from(details.id),
        u32::try_from(details.group),
        u32::try_from(details.config),
        u32::try_from(details.state),
    ) else {
        return Some(Entity::Other);
    };
    if group == 0 || config == 0 {
        return Some(Entity::Other);
    }
    let Some(position) = motion.and_then(position) else {
        return Some(Entity::Other);
    };
    Some(Entity::Gadget(GadgetSighting {
        entity,
        gadget,
        group,
        config,
        state,
        position,
    }))
}

/// The gadgets and drops an entity-appear names (`SceneEntityAppearNotify`),
/// or `None` when this is not one.
///
/// The shape: one repeated message field (the entity list) beside varints
/// only (the appear type and its parameter); every entry an entity (a type
/// and an id), at least one of them a gadget with its group and config or,
/// when a varint beside the list is the appear type of dropped things
/// (`APPEAR_DROP`), an item on the ground naming its owner. Every gadget
/// is returned, chest or not, and every drop, whoever its owner: the caller
/// keeps the ones it knows.
pub fn matches_entity_appear(bytes: &[u8]) -> Option<EntityAppear> {
    // First, without allocating: is it the shape at all?
    let mut list = None;
    let (mut gadgets, mut drops, mut dropped) = (0usize, 0usize, false);
    for field in Fields::of(bytes) {
        match field.ok()? {
            (_, Field::Varint(value)) => dropped |= value == APPEAR_DROP,
            (number, Field::Bytes(entry)) => {
                if *list.get_or_insert(number) != number {
                    return None;
                }
                match entity(entry)? {
                    Entity::Gadget(_) => gadgets += 1,
                    Entity::Drop(_) => drops += 1,
                    Entity::Other => {}
                }
            }
            _ => return None,
        }
    }
    let list = list?;
    if !dropped {
        drops = 0;
    }
    if gadgets == 0 && drops == 0 {
        return None;
    }
    let mut out = EntityAppear {
        gadgets: Vec::with_capacity(gadgets),
        drops: Vec::with_capacity(drops),
        sent_ms: None,
    };
    for field in Fields::of(bytes) {
        if let Ok((number, Field::Bytes(entry))) = field
            && number == list
        {
            match entity(entry) {
                Some(Entity::Gadget(sighting)) => out.gadgets.push(sighting),
                Some(Entity::Drop(drop)) if dropped => out.drops.push(drop),
                _ => {}
            }
        }
    }
    Some(out)
}

/// One credited item of an item hint: `(item id, count)` from an entry of
/// varints at fields 1 (id), 2 (count), 3 (the "new" flag, 1 on an item the
/// account never held before: a furnishing blueprint from a Remarkable
/// chest) and 4 (a guid) only.
fn hint_item(bytes: &[u8]) -> Option<(u32, u32)> {
    let (mut id, mut count) = (None, None);
    for field in Fields::of(bytes) {
        match field.ok()? {
            (1, Field::Varint(v)) => id = Some(v),
            (2, Field::Varint(v)) => count = Some(v),
            (3, Field::Varint(0 | 1)) | (4, Field::Varint(_)) => {}
            _ => return None,
        }
    }
    let (id, count) = (id?, count?);
    (ITEM_IDS.contains(&id) && ITEM_COUNTS.contains(&count)).then_some((id as u32, count as u32))
}

/// An item hint (`ItemAddHintNotify`), or `None`.
///
/// The shape: exactly one varint (the reason) beside one or more entries
/// (each item and its count; at most `MAX_HINT_ITEMS`) that hold only
/// varints at fields 1, 2, 3 (a flag) and 4. Hints of every reason pass: the caller
/// keeps the reason that means a chest was opened.
pub fn matches_item_hint(bytes: &[u8]) -> Option<ItemHint> {
    let (mut reason, mut items) = (None, 0usize);
    for field in Fields::of(bytes) {
        match field.ok()? {
            (_, Field::Varint(value)) => {
                if reason.replace(value).is_some() {
                    return None;
                }
            }
            (_, Field::Bytes(entry)) => {
                hint_item(entry)?;
                items += 1;
                if items > MAX_HINT_ITEMS {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let reason = u32::try_from(reason?).ok()?;
    if items == 0 {
        return None;
    }
    let items = Fields::of(bytes)
        .filter_map(|field| match field {
            Ok((_, Field::Bytes(entry))) => hint_item(entry),
            _ => None,
        })
        .collect();
    Some(ItemHint {
        reason,
        items,
        sent_ms: None,
    })
}

/// A chest opening notify *candidate* (`WorldChestOpenNotify`), or `None`.
///
/// The shape: exactly three fields, all varints, with three field numbers;
/// one of them a group id ([`GROUP_IDS`]), the other two below it and the
/// smaller one a plausible scene id ([`SCENE_IDS`]). A dozen messages share
/// a shape like it (an entity id and two small numbers): the caller
/// believes one only when one field holds the scene the player is in and
/// the group with the other field names a chest it saw this login.
pub fn matches_chest_opening(bytes: &[u8]) -> Option<ChestOpening> {
    let mut values = [(0u32, 0u64); 3];
    let mut count = 0;
    for field in Fields::of(bytes) {
        let (number, Field::Varint(value)) = field.ok()? else {
            return None;
        };
        if count == 3 || values[..count].iter().any(|(seen, _)| *seen == number) {
            return None;
        }
        values[count] = (number, value);
        count += 1;
    }
    if count != 3 {
        return None;
    }
    values.sort_unstable_by_key(|(_, value)| *value);
    let [(low_field, low), (mid_field, mid), (_, group)] = values;
    if !GROUP_IDS.contains(&group) || GROUP_IDS.contains(&mid) || !SCENE_IDS.contains(&low) {
        return None;
    }
    Some(ChestOpening {
        group: group as u32,
        others: [
            (low_field, low as u32),
            (mid_field, u32::try_from(mid).ok()?),
        ],
        sent_ms: None,
    })
}

/// A gadget state notify *candidate* (`GadgetStateNotify`: an entity id,
/// its gadget's new state, a flag), or `None`.
///
/// The shape: one to three fields, all varints, with different field
/// numbers; exactly one of them an entity id (`ENTITY_IDS`) and the
/// others below 1000. A state of 0 and a flag of 0 are absent on the wire,
/// so the entity id may stand alone. Many small messages share the shape
/// (an interaction, a gadget's play, an opening notify): the caller
/// believes one only for the entity of a world object it holds, and only
/// from the command it learned carries them (`teyvatme_core`'s object
/// state).
pub fn matches_gadget_state(bytes: &[u8]) -> Option<GadgetState> {
    let mut entity = None;
    let mut others = [(0u32, 0u32); 2];
    let mut count = 0usize;
    let mut numbers = [0u32; 3];
    for (fields, field) in Fields::of(bytes).enumerate() {
        let (number, Field::Varint(value)) = field.ok()? else {
            return None;
        };
        if fields == 3 || numbers[..fields].contains(&number) {
            return None;
        }
        numbers[fields] = number;
        if ENTITY_IDS.contains(&value) {
            if entity.is_some() {
                return None;
            }
            entity = Some((number, value as u32));
        } else if GADGET_STATES.contains(&value) && count < 2 {
            others[count] = (number, value as u32);
            count += 1;
        } else {
            return None;
        }
    }
    let (entity_field, entity) = entity?;
    Some(GadgetState {
        entity,
        entity_field,
        others,
        count: count as u8,
        sent_ms: None,
    })
}

/// The scene a scene enter notify names (`PlayerEnterSceneNotify`), or
/// `None` when this is not one.
///
/// The shape: a well-formed message holding exactly one scene transaction,
/// a string `<scene>-<uid>-<unix seconds>-<count>` (all digits); the scene
/// is its first number ([`SCENE_IDS`]). No other 7.2 message carries such a
/// string.
pub fn matches_enter_scene(bytes: &[u8]) -> Option<u32> {
    let mut found = None;
    for field in Fields::of(bytes) {
        if let (_, Field::Bytes(text)) = field.ok()?
            && let Some(scene) = scene_transaction(text)
        {
            if found.is_some() {
                return None;
            }
            found = Some(scene);
        }
    }
    found
}

/// The scene of a scene transaction string, or `None` when `text` is not
/// one: four runs of digits joined by `-`, the scene 1-5 digits, the UID
/// 6-10, the time 9-10, the count 1-10.
fn scene_transaction(text: &[u8]) -> Option<u32> {
    if !(10..=48).contains(&text.len()) || !text[0].is_ascii_digit() {
        return None;
    }
    let mut parts = text.split(|byte| *byte == b'-');
    let mut next = |lengths: std::ops::RangeInclusive<usize>| {
        parts
            .next()
            .filter(|part| lengths.contains(&part.len()) && part.iter().all(u8::is_ascii_digit))
    };
    let scene = next(1..=5)?;
    next(6..=10)?;
    next(9..=10)?;
    next(1..=10)?;
    if parts.next().is_some() {
        return None;
    }
    let scene = scene
        .iter()
        .fold(0u64, |acc, digit| acc * 10 + u64::from(digit - b'0'));
    SCENE_IDS.contains(&scene).then_some(scene as u32)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Wire-format writers for synthetic messages (made-up values only).
    pub(crate) fn varint(out: &mut Vec<u8>, mut value: u64) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    pub(crate) fn field_varint(out: &mut Vec<u8>, number: u32, value: u64) {
        varint(out, u64::from(number) << 3);
        varint(out, value);
    }

    pub(crate) fn field_bytes(out: &mut Vec<u8>, number: u32, bytes: &[u8]) {
        varint(out, (u64::from(number) << 3) | 2);
        varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    pub(crate) fn field_float(out: &mut Vec<u8>, number: u32, value: f32) {
        varint(out, (u64::from(number) << 3) | 5);
        out.extend_from_slice(&value.to_bits().to_le_bytes());
    }

    /// A gadget entity as 7.2 sends one (with props and a few other fields
    /// beside, like the real ones).
    pub(crate) fn gadget_entity(
        entity_id: u64,
        gadget: u64,
        group: u64,
        config: u64,
        state: u64,
        pos: [f32; 3],
    ) -> Vec<u8> {
        let mut vector = Vec::new();
        for (n, v) in pos.iter().enumerate() {
            if *v != 0.0 {
                field_float(&mut vector, n as u32 + 1, *v);
            }
        }
        let mut motion = Vec::new();
        field_bytes(&mut motion, 1, &vector);
        field_bytes(&mut motion, 2, &[]);
        let mut details = Vec::new();
        field_varint(&mut details, 1, gadget);
        field_varint(&mut details, 2, group);
        field_varint(&mut details, 3, config);
        if state != 0 {
            field_varint(&mut details, 6, state);
        }
        field_varint(&mut details, 9, 1);
        field_varint(&mut details, 10, 1);
        let mut prop = Vec::new();
        field_varint(&mut prop, 1, 4001);
        let mut entity = Vec::new();
        field_varint(&mut entity, 1, ENTITY_GADGET);
        field_varint(&mut entity, 2, entity_id);
        field_bytes(&mut entity, 4, &motion);
        field_bytes(&mut entity, 5, &prop);
        field_varint(&mut entity, 7, 1);
        field_bytes(&mut entity, 13, &details);
        field_bytes(&mut entity, 21, &[8, 1]);
        entity
    }

    pub(crate) fn avatar_entity(entity_id: u64) -> Vec<u8> {
        let mut entity = Vec::new();
        field_varint(&mut entity, 1, 1);
        field_varint(&mut entity, 2, entity_id);
        field_bytes(&mut entity, 10, &[8, 7]);
        entity
    }

    /// An entity-appear: the list at `list_field`, the appear type beside.
    pub(crate) fn entity_appear(list_field: u32, entities: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for entity in entities {
            field_bytes(&mut out, list_field, entity);
        }
        field_varint(&mut out, 9, 12);
        out
    }

    pub(crate) fn opening(fields: [(u32, u64); 3]) -> Vec<u8> {
        let mut out = Vec::new();
        for (number, value) in fields {
            field_varint(&mut out, number, value);
        }
        out
    }

    pub(crate) fn enter_scene(scene: u32) -> Vec<u8> {
        let mut out = Vec::new();
        field_varint(&mut out, 1, 9715);
        field_varint(&mut out, 6, 1_796_000_000_000);
        field_varint(&mut out, 11, 812_345_678);
        field_bytes(&mut out, 14, &[13, 0, 0, 128, 63]);
        let text = format!("{scene}-812345678-1796000000-41");
        field_bytes(&mut out, 293, text.as_bytes());
        out
    }

    #[test]
    fn an_entity_appear_names_its_gadgets() {
        let message = entity_appear(
            2,
            &[
                avatar_entity(16_777_217),
                gadget_entity(
                    67_109_000,
                    70_211_001,
                    133_001_005,
                    5001,
                    101,
                    [2310.123, 250.5, -760.34],
                ),
                gadget_entity(
                    67_109_001,
                    70_360_001,
                    133_001_005,
                    5002,
                    0,
                    [0.0, 0.0, 7.0],
                ),
            ],
        );
        let found = matches_entity_appear(&message).unwrap().gadgets;
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0],
            GadgetSighting {
                entity: 67_109_000,
                gadget: 70_211_001,
                group: 133_001_005,
                config: 5001,
                state: 101,
                position: [2310.123, 250.5, -760.34],
            }
        );
        // An absent state and absent coordinates read as 0.
        assert_eq!(found[1].state, 0);
        assert_eq!(found[1].position, [0.0, 0.0, 7.0]);
        // The list may sit at any field number.
        let moved = entity_appear(
            7,
            &[gadget_entity(
                67_109_000,
                70_211_001,
                133_001_005,
                5001,
                0,
                [1.0; 3],
            )],
        );
        assert_eq!(matches_entity_appear(&moved).unwrap().gadgets.len(), 1);
    }

    /// An item lying on the ground, dropped by `owner`: a material with its
    /// count, or a piece of equipment (`count` `None`).
    pub(crate) fn drop_entity(
        entity_id: u64,
        owner: u64,
        item: u64,
        count: Option<u64>,
    ) -> Vec<u8> {
        let mut stack = Vec::new();
        match count {
            Some(count) => {
                let mut material = Vec::new();
                field_varint(&mut material, 1, count);
                field_bytes(&mut stack, 5, &material);
            }
            None => field_bytes(&mut stack, 6, &[8, 1]),
        }
        let mut thing = Vec::new();
        field_varint(&mut thing, 1, item);
        field_varint(&mut thing, 2, (812_345_678 << 32) | 77);
        thing.extend_from_slice(&stack);
        let mut trifle = Vec::new();
        field_bytes(&mut trifle, 1, &thing);
        let mut details = Vec::new();
        field_varint(&mut details, 1, 70_600_041);
        field_varint(&mut details, 4, owner);
        field_varint(&mut details, 5, 5);
        field_bytes(&mut details, 67, &trifle);
        let mut motion = Vec::new();
        let mut vector = Vec::new();
        field_float(&mut vector, 1, 1.5);
        field_bytes(&mut motion, 1, &vector);
        let mut entity = Vec::new();
        field_varint(&mut entity, 1, ENTITY_GADGET);
        field_varint(&mut entity, 2, entity_id);
        field_bytes(&mut entity, 4, &motion);
        field_bytes(&mut entity, 13, &details);
        entity
    }

    /// An entity-appear of another appear type than drops (1: met).
    fn entity_appear_met(entities: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for entity in entities {
            field_bytes(&mut out, 2, entity);
        }
        field_varint(&mut out, 9, 1);
        out
    }

    #[test]
    fn an_appear_of_dropped_things_names_each_item_and_its_owner() {
        let message = entity_appear(
            2,
            &[
                drop_entity(67_110_001, 67_109_000, 202, Some(1234)),
                drop_entity(67_110_002, 67_109_000, 15_401, None),
                drop_entity(67_110_003, 67_109_555, 104_002, Some(3)),
            ],
        );
        let found = matches_entity_appear(&message).unwrap();
        assert!(found.gadgets.is_empty());
        assert_eq!(
            found.drops,
            [
                DropSighting {
                    entity: 67_110_001,
                    owner: 67_109_000,
                    item: 202,
                    count: 1234,
                },
                DropSighting {
                    entity: 67_110_002,
                    owner: 67_109_000,
                    item: 15_401,
                    count: 1,
                },
                DropSighting {
                    entity: 67_110_003,
                    owner: 67_109_555,
                    item: 104_002,
                    count: 3,
                },
            ]
        );
        // Beside gadgets in the same list.
        let chest = gadget_entity(67_109_000, 70_211_001, 133_001_005, 5001, 0, [1.0; 3]);
        let both = entity_appear(
            2,
            &[
                chest.clone(),
                drop_entity(67_110_001, 67_109_000, 202, Some(5)),
            ],
        );
        let found = matches_entity_appear(&both).unwrap();
        assert_eq!((found.gadgets.len(), found.drops.len()), (1, 1));
        // Not an appear of dropped things: no drops, and without a gadget
        // it is nothing.
        let met = entity_appear_met(&[drop_entity(67_110_001, 67_109_000, 202, Some(5))]);
        assert_eq!(matches_entity_appear(&met), None);
        let met = entity_appear_met(&[chest, drop_entity(67_110_001, 67_109_000, 202, Some(5))]);
        assert!(matches_entity_appear(&met).unwrap().drops.is_empty());
        // No owner, no item, a count of 0, an item id of 0: no drop.
        for bad in [
            drop_entity(67_110_001, 0, 202, Some(5)),
            drop_entity(67_110_001, 67_109_000, 0, Some(5)),
            drop_entity(67_110_001, 67_109_000, 202, Some(0)),
        ] {
            assert_eq!(matches_entity_appear(&entity_appear(2, &[bad])), None);
        }
    }

    fn hint(reason: u64, items: &[(u64, u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        field_varint(&mut out, 5, reason);
        for (item, count) in items {
            let mut entry = Vec::new();
            field_varint(&mut entry, 1, *item);
            field_varint(&mut entry, 2, *count);
            field_bytes(&mut out, 9, &entry);
        }
        out
    }

    #[test]
    fn an_item_hint_names_its_reason_and_items() {
        let found = matches_item_hint(&hint(39, &[(202, 1234), (201, 2)])).unwrap();
        assert_eq!(found.reason, 39);
        assert_eq!(found.items, [(202, 1234), (201, 2)]);
        // An entry may carry the item's guid at 4.
        let mut message = hint(42, &[]);
        let mut entry = Vec::new();
        field_varint(&mut entry, 1, 15_401);
        field_varint(&mut entry, 2, 1);
        field_varint(&mut entry, 4, (812_345_678 << 32) | 9);
        field_bytes(&mut message, 9, &entry);
        assert_eq!(matches_item_hint(&message).unwrap().items, [(15_401, 1)]);
        // An item the account never held is flagged new at 3 (7.2, a
        // Remarkable chest's blueprint): read like any other.
        let mut first = hint(39, &[(202, 300)]);
        let mut entry = Vec::new();
        field_varint(&mut entry, 1, 390_803);
        field_varint(&mut entry, 2, 1);
        field_varint(&mut entry, 3, 1);
        field_varint(&mut entry, 4, (812_345_678 << 32) | 10);
        field_bytes(&mut first, 9, &entry);
        assert_eq!(
            matches_item_hint(&first).unwrap().items,
            [(202, 300), (390_803, 1)]
        );
        // Not it: no item, two varints, an entry with another field, a
        // count of 0 or past the cap, a fixed field, too many items.
        assert_eq!(matches_item_hint(&hint(39, &[])), None);
        let mut two = hint(39, &[(202, 1)]);
        field_varint(&mut two, 6, 1);
        assert_eq!(matches_item_hint(&two), None);
        let mut other = hint(39, &[]);
        let mut entry = Vec::new();
        field_varint(&mut entry, 1, 202);
        field_varint(&mut entry, 2, 1);
        field_varint(&mut entry, 5, 1);
        field_bytes(&mut other, 9, &entry);
        assert_eq!(matches_item_hint(&other), None);
        let mut flag = hint(39, &[]);
        let mut entry = Vec::new();
        field_varint(&mut entry, 1, 202);
        field_varint(&mut entry, 2, 1);
        field_varint(&mut entry, 3, 2);
        field_bytes(&mut flag, 9, &entry);
        assert_eq!(matches_item_hint(&flag), None);
        assert_eq!(matches_item_hint(&hint(39, &[(202, 0)])), None);
        assert_eq!(matches_item_hint(&hint(39, &[(202, 1_000_001)])), None);
        let mut fixed = hint(39, &[(202, 1)]);
        field_float(&mut fixed, 7, 1.0);
        assert_eq!(matches_item_hint(&fixed), None);
        let many: Vec<(u64, u64)> = (0..65).map(|n| (100_000 + n, 1)).collect();
        assert_eq!(matches_item_hint(&hint(39, &many)), None);
        assert_eq!(matches_item_hint(&[]), None);
    }

    #[test]
    fn other_shapes_are_not_an_entity_appear() {
        let chest = gadget_entity(67_109_000, 70_211_001, 133_001_005, 5001, 0, [1.0; 3]);
        // No gadget at all: an avatar only.
        assert_eq!(
            matches_entity_appear(&entity_appear(2, &[avatar_entity(16_777_217)])),
            None
        );
        // A map of numbers (entries with fields 1 and 2): no gadget.
        let mut map = Vec::new();
        let mut entry = Vec::new();
        field_varint(&mut entry, 1, 4);
        field_varint(&mut entry, 2, 9);
        field_bytes(&mut map, 3, &entry);
        assert_eq!(matches_entity_appear(&map), None);
        // Two lists.
        let mut two = entity_appear(2, std::slice::from_ref(&chest));
        field_bytes(&mut two, 3, &chest);
        assert_eq!(matches_entity_appear(&two), None);
        // A fixed field beside the list.
        let mut fixed = entity_appear(2, std::slice::from_ref(&chest));
        field_float(&mut fixed, 5, 1.0);
        assert_eq!(matches_entity_appear(&fixed), None);
        // An entry that is not an entity (no id), or not a message.
        let mut no_id = Vec::new();
        field_varint(&mut no_id, 1, 4);
        assert_eq!(
            matches_entity_appear(&entity_appear(2, &[chest.clone(), no_id])),
            None
        );
        assert_eq!(
            matches_entity_appear(&entity_appear(2, &[chest.clone(), vec![0xff]])),
            None
        );
        // Cut short.
        let whole = entity_appear(2, std::slice::from_ref(&chest));
        assert_eq!(matches_entity_appear(&whole[..whole.len() - 3]), None);
        // A gadget without its group is no sighting.
        let mut details = Vec::new();
        field_varint(&mut details, 1, 70_211_001);
        field_varint(&mut details, 3, 5001);
        let mut loose = Vec::new();
        field_varint(&mut loose, 1, 4);
        field_varint(&mut loose, 2, 67_109_000);
        field_bytes(&mut loose, 13, &details);
        assert_eq!(matches_entity_appear(&entity_appear(2, &[loose])), None);
        assert_eq!(matches_entity_appear(&[]), None);
    }

    #[test]
    fn a_gadget_state_is_an_entity_id_beside_small_numbers() {
        let entity = 0x2000_0000 + 1234;
        let found = matches_gadget_state(&opening([(2, entity), (3, 203), (7, 1)])).unwrap();
        assert_eq!(
            found,
            GadgetState {
                entity: entity as u32,
                entity_field: 2,
                others: [(3, 203), (7, 1)],
                count: 2,
                sent_ms: None,
            }
        );
        assert_eq!(found.others(), [(3, 203), (7, 1)]);
        // A state of 0 or a flag of 0 is absent on the wire.
        let mut two = Vec::new();
        field_varint(&mut two, 3, 201);
        field_varint(&mut two, 2, entity);
        let found = matches_gadget_state(&two).unwrap();
        assert_eq!((found.entity_field, found.others()), (2, &[(3, 201)][..]));
        let mut alone = Vec::new();
        field_varint(&mut alone, 2, entity);
        assert_eq!(matches_gadget_state(&alone).unwrap().others(), []);
        // Two entity ids, no entity id, a number too large, a repeated
        // field, a fourth field, a field that is no varint.
        assert_eq!(
            matches_gadget_state(&opening([(2, entity), (3, entity + 1), (7, 1)])),
            None
        );
        assert_eq!(
            matches_gadget_state(&opening([(2, 5), (3, 203), (7, 1)])),
            None
        );
        assert_eq!(
            matches_gadget_state(&opening([(2, entity), (3, 7004), (7, 1)])),
            None
        );
        assert_eq!(
            matches_gadget_state(&opening([(2, entity), (2, 203), (7, 1)])),
            None
        );
        let mut four = opening([(2, entity), (3, 203), (7, 1)]);
        field_varint(&mut four, 9, 1);
        assert_eq!(matches_gadget_state(&four), None);
        let mut text = alone.clone();
        field_bytes(&mut text, 5, b"x");
        assert_eq!(matches_gadget_state(&text), None);
        assert_eq!(matches_gadget_state(&[]), None);
    }

    #[test]
    fn an_opening_names_a_group_and_two_smaller_numbers() {
        let found =
            matches_chest_opening(&opening([(1, 133_001_007), (7, 7004), (14, 3)])).unwrap();
        assert_eq!(
            found,
            ChestOpening {
                group: 133_001_007,
                others: [(14, 3), (7, 7004)],
                sent_ms: None,
            }
        );
        // Any field numbers, any order; a config below the scene too.
        let found = matches_chest_opening(&opening([(14, 11), (3, 511_002_004), (9, 2)])).unwrap();
        assert_eq!(found.others, [(9, 2), (14, 11)]);
        // Not it: two values in the group block, no group, a zero, a fourth
        // field, a repeated field number, a non-varint field.
        assert_eq!(
            matches_chest_opening(&opening([(1, 133_001_007), (7, 133_001_008), (14, 3)])),
            None
        );
        assert_eq!(
            matches_chest_opening(&opening([(1, 99_999_999), (7, 7004), (14, 3)])),
            None
        );
        assert_eq!(
            matches_chest_opening(&opening([(1, 133_001_007), (7, 7004), (14, 0)])),
            None
        );
        assert_eq!(
            matches_chest_opening(&opening([(1, 1 << 31), (7, 7004), (14, 3)])),
            None
        );
        let mut four = opening([(1, 133_001_007), (7, 7004), (14, 3)]);
        field_varint(&mut four, 2, 1);
        assert_eq!(matches_chest_opening(&four), None);
        assert_eq!(
            matches_chest_opening(&opening([(1, 133_001_007), (1, 7004), (14, 3)])),
            None
        );
        let mut text = opening([(1, 133_001_007), (7, 7004), (14, 3)]);
        text.truncate(text.len() - 2);
        field_bytes(&mut text, 14, b"x");
        assert_eq!(matches_chest_opening(&text), None);
        assert_eq!(matches_chest_opening(&[]), None);
    }

    #[test]
    fn a_scene_enter_names_its_scene() {
        assert_eq!(matches_enter_scene(&enter_scene(3)), Some(3));
        assert_eq!(matches_enter_scene(&enter_scene(51195)), Some(51195));
        // Not a transaction: a scene of six digits, a scene 0, a part that
        // is not digits, five parts, a second transaction.
        for text in [
            "123456-812345678-1796000000-41",
            "0-812345678-1796000000-41",
            "3-81234x678-1796000000-41",
            "3-812345678-1796000000-41-1",
            "3-812345678-179600-41",
            "3_812345678_1796000000_41",
        ] {
            let mut message = Vec::new();
            field_bytes(&mut message, 5, text.as_bytes());
            assert_eq!(matches_enter_scene(&message), None, "{text}");
        }
        let mut twice = enter_scene(3);
        field_bytes(&mut twice, 294, b"3-812345678-1796000000-42");
        assert_eq!(matches_enter_scene(&twice), None);
        let whole = enter_scene(3);
        assert_eq!(matches_enter_scene(&whole[..whole.len() - 1]), None);
        assert_eq!(matches_enter_scene(&[]), None);
    }

    #[test]
    fn a_header_names_its_send_time() {
        let mut head = Vec::new();
        field_varint(&mut head, 1, 9);
        field_varint(&mut head, 2, 41);
        field_varint(&mut head, 6, 1_796_000_000_123);
        field_bytes(&mut head, 11, &[8, 1]);
        assert_eq!(header_sent_ms(&head), Some(1_796_000_000_123));
        // None without it, at 0, or cut short.
        let mut bare = Vec::new();
        field_varint(&mut bare, 1, 9);
        assert_eq!(header_sent_ms(&bare), None);
        let mut zero = Vec::new();
        field_varint(&mut zero, 6, 0);
        assert_eq!(header_sent_ms(&zero), None);
        assert_eq!(header_sent_ms(&head[..head.len() - 1]), None);
        assert_eq!(header_sent_ms(&[]), None);
    }

    #[test]
    fn the_matchers_refuse_one_anothers_messages() {
        let appear = entity_appear(
            2,
            &[gadget_entity(
                67_109_000,
                70_211_001,
                133_001_005,
                5001,
                0,
                [1.0; 3],
            )],
        );
        let open = opening([(1, 133_001_007), (7, 7004), (14, 3)]);
        let scene = enter_scene(3);
        let credit = hint(39, &[(202, 1234)]);
        assert_eq!(matches_item_hint(&appear), None);
        assert_eq!(matches_item_hint(&open), None);
        assert_eq!(matches_item_hint(&scene), None);
        assert_eq!(matches_entity_appear(&credit), None);
        assert_eq!(matches_chest_opening(&credit), None);
        assert_eq!(matches_enter_scene(&credit), None);
        assert_eq!(matches_chest_opening(&appear), None);
        assert_eq!(matches_enter_scene(&appear), None);
        assert_eq!(matches_entity_appear(&open), None);
        assert_eq!(matches_enter_scene(&open), None);
        assert_eq!(matches_entity_appear(&scene), None);
        assert_eq!(matches_chest_opening(&scene), None);
    }
}
