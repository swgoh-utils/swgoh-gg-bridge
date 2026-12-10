//! The swgoh.gg API surface the bridge reproduces.
//!
//! This crate is the single source of truth for *which* swgoh.gg paths exist. The recorder walks it to
//! decide what to capture and the server walks it to decide what to route, so the two cannot drift.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A swgoh.gg endpoint that takes no parameters and changes only when the game data does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StaticEndpoint {
    Units,
    Characters,
    Ships,
    Gear,
    Abilities,
    StatDefinitions,
    DatacronAffixTemplateSets,
    DatacronSets,
    DatacronTemplates,
}

impl StaticEndpoint {
    pub const ALL: [Self; 9] = [
        Self::Units,
        Self::Characters,
        Self::Ships,
        Self::Gear,
        Self::Abilities,
        Self::StatDefinitions,
        Self::DatacronAffixTemplateSets,
        Self::DatacronSets,
        Self::DatacronTemplates,
    ];

    /// The path segment after `/api/`, which is also the capture file stem.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Units => "units",
            Self::Characters => "characters",
            Self::Ships => "ships",
            Self::Gear => "gear",
            Self::Abilities => "abilities",
            Self::StatDefinitions => "stat-definitions",
            Self::DatacronAffixTemplateSets => "datacron-affix-template-sets",
            Self::DatacronSets => "datacron-sets",
            Self::DatacronTemplates => "datacron-templates",
        }
    }

    /// The swgoh.gg path, with its trailing slash: `/api/units/`.
    pub fn path(self) -> String {
        format!("/api/{}/", self.slug())
    }
}

/// Path segment of the per-player endpoint: `/api/player/<ally_code>/`.
pub const PLAYER_SLUG: &str = "player";
/// Path segment of the per-guild endpoint: `/api/guild-profile/<guild_id>/`.
pub const GUILD_PROFILE_SLUG: &str = "guild-profile";

/// The swgoh.gg path for one player: `/api/player/123456789/`.
pub fn player_path(ally_code: &AllyCode) -> String {
    format!("/api/{PLAYER_SLUG}/{ally_code}/")
}

/// The swgoh.gg path for one guild: `/api/guild-profile/<guild_id>/`.
pub fn guild_profile_path(guild_id: &GuildId) -> String {
    format!("/api/{GUILD_PROFILE_SLUG}/{guild_id}/")
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("ally code must be 9 digits (dashes allowed), got {0:?}")]
    AllyCode(String),
    #[error("guild id must be 1-64 characters of A-Z, a-z, 0-9, '-' or '_', got {0:?}")]
    GuildId(String),
}

/// A 9-digit ally code, stored without dashes.
///
/// Parsing is the only way to build one, so a value of this type is always safe to place in a URL path
/// or a file name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AllyCode(String);

impl AllyCode {
    pub fn parse(input: &str) -> Result<Self, IdError> {
        let digits: String = input.chars().filter(|c| *c != '-').collect();
        if digits.len() == 9 && digits.bytes().all(|b| b.is_ascii_digit()) {
            Ok(Self(digits))
        } else {
            Err(IdError::AllyCode(input.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A game guild id, the same value swgoh.gg and Comlink both use.
///
/// Restricted to URL- and filename-safe characters for the same reason as [`AllyCode`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GuildId(String);

impl GuildId {
    pub fn parse(input: &str) -> Result<Self, IdError> {
        let valid = (1..=64).contains(&input.len())
            && input.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if valid { Ok(Self(input.to_owned())) } else { Err(IdError::GuildId(input.to_owned())) }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

macro_rules! string_newtype_impls {
    ($ty:ident) => {
        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl TryFrom<String> for $ty {
            type Error = IdError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::parse(&value)
            }
        }

        impl From<$ty> for String {
            fn from(value: $ty) -> Self {
                value.0
            }
        }
    };
}

string_newtype_impls!(AllyCode);
string_newtype_impls!(GuildId);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_paths_match_swgoh_gg() {
        let paths: Vec<String> = StaticEndpoint::ALL.iter().map(|e| e.path()).collect();
        assert_eq!(
            paths,
            [
                "/api/units/",
                "/api/characters/",
                "/api/ships/",
                "/api/gear/",
                "/api/abilities/",
                "/api/stat-definitions/",
                "/api/datacron-affix-template-sets/",
                "/api/datacron-sets/",
                "/api/datacron-templates/",
            ]
        );
    }

    #[test]
    fn ally_code_accepts_dashes_and_normalizes() {
        let code = AllyCode::parse("123-456-789").unwrap();
        assert_eq!(code.as_str(), "123456789");
        assert_eq!(player_path(&code), "/api/player/123456789/");
    }

    #[test]
    fn ally_code_rejects_wrong_length_and_non_digits() {
        for bad in ["", "12345678", "1234567890", "12345678a", "../../etc", "１２３４５６７８９"] {
            assert!(AllyCode::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn guild_id_rejects_path_characters() {
        assert_eq!(guild_profile_path(&GuildId::parse("aB3_-x").unwrap()), "/api/guild-profile/aB3_-x/");
        for bad in ["", "a/b", "..", "a b", "a?b", &"x".repeat(65)] {
            assert!(GuildId::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn ids_validate_on_deserialize() {
        assert!(serde_json::from_str::<AllyCode>("\"123456789\"").is_ok());
        assert!(serde_json::from_str::<AllyCode>("\"nope\"").is_err());
        assert!(serde_json::from_str::<GuildId>("\"a/b\"").is_err());
    }
}
