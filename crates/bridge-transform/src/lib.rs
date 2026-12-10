//! Turns Comlink responses into swgoh.gg's responses.
//!
//! Everything here is a pure function of its inputs. For the static endpoints: parse Comlink's `/data`,
//! `/localization` and `/enums` responses, build an [`Index`] over them, and ask [`build`] for an
//! endpoint. For a guild: [`guild::profile`]. For a player: [`player::response`]. No I/O, so the same code serves the bridge and the
//! conformance tests that score it against recorded swgoh.gg responses.

use std::borrow::Cow;
use std::collections::HashMap;

use bridge_core::StaticEndpoint;
use serde_json::Value;

pub mod archive;
pub mod calc;
pub mod conformance;
pub mod game;
pub mod guild;
pub mod player;
pub mod text;

mod abilities;
mod datacrons;
mod gear;
mod stats;
mod units;

pub use archive::Archive;
use game::{Ability, Category, Equipment, GameData, Recipe, Skill, Unit};
use text::{Localization, strip_markup};

/// Where swgoh.gg's own links point. The bridge reproduces them unchanged, so a client that follows
/// `url` or loads `image` keeps working for as long as those hosts do.
const GG_SITE: &str = "//swgoh.gg";
const GG_ASSETS: &str = "https://game-assets.swgoh.gg/textures";

/// Comlink's `/enums` response: enum name, then member name to value.
pub type Enums = HashMap<String, HashMap<String, i64>>;

/// Lookup tables over one game-data version, built once and shared by every endpoint.
#[derive(Debug)]
pub struct Index<'a> {
    game: &'a GameData,
    loc: &'a Localization,
    enums: &'a Enums,
    archive: &'a Archive,
    /// The units swgoh.gg lists: one record per unit, at seven stars, obtainable now.
    playable: Vec<&'a Unit>,
    skills: HashMap<&'a str, &'a Skill>,
    abilities: HashMap<&'a str, &'a Ability>,
    categories: HashMap<&'a str, &'a Category>,
    recipes: HashMap<&'a str, &'a Recipe>,
    equipment: HashMap<&'a str, &'a Equipment>,
}

impl<'a> Index<'a> {
    pub fn new(game: &'a GameData, loc: &'a Localization, enums: &'a Enums, archive: &'a Archive) -> Self {
        // Comlink has one unit record per rarity. Seven stars is the one swgoh.gg describes.
        let playable: Vec<&Unit> =
            game.units.iter().filter(|u| u.rarity == 7 && u.obtainable && u.obtainable_time == "0").collect();
        Self {
            game,
            loc,
            enums,
            archive,
            playable,
            skills: game.skill.iter().map(|s| (s.id.as_str(), s)).collect(),
            abilities: game.ability.iter().map(|a| (a.id.as_str(), a)).collect(),
            categories: game.category.iter().map(|c| (c.id.as_str(), c)).collect(),
            recipes: game.recipe.iter().map(|r| (r.id.as_str(), r)).collect(),
            equipment: game.equipment.iter().map(|e| (e.id.as_str(), e)).collect(),
        }
    }

    /// The display text for a localization key, with the game's inline markup removed.
    fn text(&self, key: &'a str) -> Cow<'a, str> {
        strip_markup(self.loc.get_or_key(key))
    }
}

/// The response body for one static endpoint, in swgoh.gg's shape.
pub fn build(endpoint: StaticEndpoint, index: &Index<'_>) -> Value {
    match endpoint {
        StaticEndpoint::Units => units::units(index),
        StaticEndpoint::Characters => units::characters(index),
        StaticEndpoint::Ships => units::ships(index),
        StaticEndpoint::Gear => gear::gear(index),
        StaticEndpoint::Abilities => abilities::abilities(index),
        StaticEndpoint::StatDefinitions => stats::stat_definitions(index),
        StaticEndpoint::DatacronAffixTemplateSets => datacrons::affix_template_sets(index),
        StaticEndpoint::DatacronSets => datacrons::sets(index),
        StaticEndpoint::DatacronTemplates => datacrons::templates(index),
    }
}

/// Serializes a response body the way swgoh.gg does: compact, with every non-ASCII character written
/// as a `\uXXXX` escape. It is the same JSON either way; matching the bytes keeps a client with a
/// careless decoder working, and lets a response be compared with a recording by hash.
pub fn to_json_bytes(body: &Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, AsciiFormatter);
    // Writing a `Value` into memory cannot fail.
    let _ = serde::Serialize::serialize(body, &mut serializer);
    bytes
}

struct AsciiFormatter;

impl serde_json::ser::Formatter for AsciiFormatter {
    fn write_string_fragment<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> std::io::Result<()> {
        let mut written = 0;
        for (position, character) in fragment.char_indices().filter(|(_, character)| !character.is_ascii()) {
            writer.write_all(&fragment.as_bytes()[written..position])?;
            // Characters outside the basic plane take two escapes, a surrogate pair.
            for unit in character.encode_utf16(&mut [0; 2]) {
                write!(writer, "\\u{unit:04x}")?;
            }
            written = position + character.len_utf8();
        }
        writer.write_all(&fragment.as_bytes()[written..])
    }
}

fn asset_url(texture: &str) -> String {
    format!("{GG_ASSETS}/{texture}.png")
}

/// Serializes a list of records. Serializing plain data structs cannot fail.
fn to_value<T: serde::Serialize>(records: &T) -> Value {
    serde_json::to_value(records).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn response_bodies_are_ascii_with_swgoh_gg_escapes() {
        let body = json!({"name": "Chirrut \u{ce}mwe", "note": "a\u{a0}b \u{1F600}", "stats": {"6": 6.0}});
        let bytes = to_json_bytes(&body);
        // I-circumflex, a no-break space, and an emoji as a surrogate pair.
        let escape = |code: &str| format!("{}u{code}", '\\');
        let expected = format!(
            r#"{{"name":"Chirrut {}mwe","note":"a{}b {}{}","stats":{{"6":6.0}}}}"#,
            escape("00ce"),
            escape("00a0"),
            escape("d83d"),
            escape("de00"),
        );
        assert!(bytes.is_ascii());
        assert_eq!(String::from_utf8(bytes.clone()).unwrap(), expected);
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), body);
    }
}
