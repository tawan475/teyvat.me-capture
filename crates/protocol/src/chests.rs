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
const GADGET_STATE_FIELD: u32 = 6;

/// Group ids run 9 digits (a scene's block of groups, 7.2: 133001005 and
/// the like) and stay below 2^31.
pub const GROUP_IDS: std::ops::Range<u64> = 100_000_000..(1 << 31);

/// Scene ids: 3 (Teyvat), 5-11, 101-, dungeons and domains up to five
/// digits (7.2: 51195).
pub const SCENE_IDS: std::ops::RangeInclusive<u64> = 1..=99_999;

/// One gadget an entity-appear named.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GadgetSighting {
    pub gadget: u32,
    pub group: u32,
    pub config: u32,
    /// The gadget's state (absent on the wire: 0).
    pub state: u32,
    /// x, y (height), z in game units (a missing coordinate is 0).
    pub position: [f32; 3],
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

/// A gadget's details (`SceneGadgetInfo`): gadget id, group, config and
/// state, or `None` when it is not one (no gadget id, group or config).
fn gadget(bytes: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let (mut id, mut group, mut config, mut state) = (0u64, 0u64, 0u64, 0u64);
    for field in Fields::of(bytes) {
        match field.ok()? {
            (GADGET_ID_FIELD, Field::Varint(v)) => id = v,
            (GADGET_GROUP_FIELD, Field::Varint(v)) => group = v,
            (GADGET_CONFIG_FIELD, Field::Varint(v)) => config = v,
            (GADGET_STATE_FIELD, Field::Varint(v)) => state = v,
            _ => {}
        }
    }
    if id == 0 || group == 0 || config == 0 {
        return None;
    }
    Some((
        u32::try_from(id).ok()?,
        u32::try_from(group).ok()?,
        u32::try_from(config).ok()?,
        u32::try_from(state).ok()?,
    ))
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

/// One entry of an entity list: `Some(gadget)` for a gadget entity with its
/// details, `Some(None)` for any other entity, `None` when it is no entity
/// (no type and id at fields 1 and 2, or malformed).
fn entity(bytes: &[u8]) -> Option<Option<GadgetSighting>> {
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
    id.filter(|id| *id > 0)?;
    if kind != ENTITY_GADGET {
        return Some(None);
    }
    let Some((gadget, group, config, state)) = details.and_then(gadget) else {
        return Some(None);
    };
    let Some(position) = motion.and_then(position) else {
        return Some(None);
    };
    Some(Some(GadgetSighting {
        gadget,
        group,
        config,
        state,
        position,
    }))
}

/// The gadgets an entity-appear names (`SceneEntityAppearNotify`), or `None`
/// when this is not one.
///
/// The shape: one repeated message field (the entity list) beside varints
/// only (the appear type and its parameter); every entry an entity (a type
/// and an id), at least one of them a gadget with its group and config.
/// Every gadget is returned, chest or not: the caller keeps the ones on its
/// allow-list.
pub fn matches_entity_appear(bytes: &[u8]) -> Option<Vec<GadgetSighting>> {
    // First, without allocating: is it the shape at all?
    let mut list = None;
    let mut gadgets = 0usize;
    for field in Fields::of(bytes) {
        match field.ok()? {
            (_, Field::Varint(_)) => {}
            (number, Field::Bytes(entry)) => {
                if *list.get_or_insert(number) != number {
                    return None;
                }
                if entity(entry)?.is_some() {
                    gadgets += 1;
                }
            }
            _ => return None,
        }
    }
    let list = list?;
    if gadgets == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(gadgets);
    for field in Fields::of(bytes) {
        if let Ok((number, Field::Bytes(entry))) = field
            && number == list
            && let Some(Some(sighting)) = entity(entry)
        {
            out.push(sighting);
        }
    }
    Some(out)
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
        let found = matches_entity_appear(&message).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0],
            GadgetSighting {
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
        assert_eq!(matches_entity_appear(&moved).unwrap().len(), 1);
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
        assert_eq!(matches_chest_opening(&appear), None);
        assert_eq!(matches_enter_scene(&appear), None);
        assert_eq!(matches_entity_appear(&open), None);
        assert_eq!(matches_enter_scene(&open), None);
        assert_eq!(matches_entity_appear(&scene), None);
        assert_eq!(matches_chest_opening(&scene), None);
    }
}
