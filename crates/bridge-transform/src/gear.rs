//! `/api/gear/`.

use std::borrow::Cow;

use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::game::{Equipment, Recipe};
use crate::{GG_SITE, Index, asset_url, to_value};

/// The credits ingredient of a recipe. swgoh.gg reports it as the recipe's `cost`.
const CREDITS: &str = "GRIND";
/// Recipes nest a few levels deep; this only guards against a cycle in bad data.
const MAX_RECIPE_DEPTH: usize = 16;

#[derive(Debug, Serialize)]
struct Gear<'a> {
    base_id: &'a str,
    recipes: Vec<GearRecipe<'a>>,
    tier: i64,
    required_level: i64,
    stats: Stats,
    mark: &'a str,
    cost: i64,
    image: String,
    url: String,
    ingredients: Vec<Amount<'a>>,
    name: Cow<'a, str>,
}

#[derive(Debug, Serialize)]
struct GearRecipe<'a> {
    base_id: &'a str,
    result_id: &'a str,
    cost: i64,
    ingredients: Vec<Amount<'a>>,
}

#[derive(Debug, Serialize)]
struct Amount<'a> {
    amount: i64,
    gear: &'a str,
}

/// Stat id to value, kept in the game's order. Values are always written as decimals (`6.0`).
#[derive(Debug)]
pub(crate) struct Stats(pub(crate) Vec<(i64, f64)>);

impl Serialize for Stats {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (stat_id, value) in &self.0 {
            map.serialize_entry(&stat_id.to_string(), value)?;
        }
        map.end()
    }
}

pub(crate) fn gear(index: &Index<'_>) -> Value {
    let mut pieces: Vec<&Equipment> = index.game.equipment.iter().collect();
    pieces.sort_by_key(|piece| piece.id.as_str());
    let records: Vec<Gear<'_>> = pieces
        .into_iter()
        .map(|piece| {
            let recipe = index.recipes.get(piece.recipe_id.as_str()).copied();
            let cost = recipe.map_or(0, credits);
            let mut raw = Vec::new();
            if recipe.is_some() {
                raw_ingredients(index, &piece.id, 1, MAX_RECIPE_DEPTH, &mut raw);
            }
            Gear {
                base_id: &piece.id,
                recipes: recipe.map(|recipe| gear_recipe(piece, recipe, cost)).into_iter().collect(),
                tier: piece.tier,
                required_level: piece.required_level,
                stats: Stats(
                    piece
                        .equipment_stat
                        .stat
                        .iter()
                        .map(|stat| (stat.unit_stat_id, fixed_point(&stat.stat_value_decimal, 4)))
                        .collect(),
                ),
                mark: &piece.mark,
                cost,
                image: asset_url(&piece.icon_key),
                url: format!("{GG_SITE}/equipment/{}/", piece.id),
                ingredients: raw,
                name: index.text(&piece.name_key),
            }
        })
        .collect();
    to_value(&records)
}

fn gear_recipe<'a>(piece: &'a Equipment, recipe: &'a Recipe, cost: i64) -> GearRecipe<'a> {
    let is_credits = |ingredient: &&crate::game::Ingredient| ingredient.id == CREDITS;
    GearRecipe {
        base_id: &recipe.id,
        result_id: &piece.id,
        cost,
        // Credits first, as swgoh.gg lists them.
        ingredients: recipe
            .ingredients
            .iter()
            .filter(is_credits)
            .chain(recipe.ingredients.iter().filter(|ingredient| !is_credits(ingredient)))
            .map(|ingredient| Amount { amount: ingredient.min_quantity, gear: &ingredient.id })
            .collect(),
    }
}

fn credits(recipe: &Recipe) -> i64 {
    recipe.ingredients.iter().find(|ingredient| ingredient.id == CREDITS).map_or(0, |i| i.min_quantity)
}

/// Expands a piece into the ingredients that have no recipe of their own, multiplying amounts down the tree.
fn raw_ingredients<'a>(index: &Index<'a>, id: &'a str, amount: i64, depth: usize, out: &mut Vec<Amount<'a>>) {
    let recipe =
        index.equipment.get(id).and_then(|piece| index.recipes.get(piece.recipe_id.as_str())).filter(|_| depth > 0);
    let Some(recipe) = recipe else {
        match out.iter_mut().find(|existing| existing.gear == id) {
            Some(existing) => existing.amount += amount,
            None => out.push(Amount { amount, gear: id }),
        }
        return;
    };
    for ingredient in recipe.ingredients.iter().filter(|ingredient| ingredient.id != CREDITS) {
        raw_ingredients(index, &ingredient.id, amount * ingredient.min_quantity, depth - 1, out);
    }
}

/// Reads a fixed-point decimal string: the integer `text` divided by 10^`places`.
pub(crate) fn fixed_point(text: &str, places: i32) -> f64 {
    text.parse::<f64>().unwrap_or(0.0) / 10f64.powi(places)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fixed_point_decimals() {
        assert_eq!(fixed_point("400000", 4), 40.0);
        assert_eq!(fixed_point("200", 4), 0.02);
        assert_eq!(fixed_point("35000000", 8), 0.35);
        assert_eq!(fixed_point("", 4), 0.0);
    }

    #[test]
    fn stats_keep_their_order_and_stay_decimal() {
        let stats = Stats(vec![(2, 40.0), (1, 600.0), (18, 0.02)]);
        assert_eq!(serde_json::to_string(&stats).unwrap(), r#"{"2":40.0,"1":600.0,"18":0.02}"#);
    }
}
