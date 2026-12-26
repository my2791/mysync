//! Recipes: what to cook, with what, and how.
//!
//! A recipe is an encrypted item like a note, of its own kind, so the
//! other apps never see one. What a recipe is, how its amounts change with
//! the number of people at the table and what two devices editing it at
//! once come to are decided here, once.
//!
//! Most recipes are not typed in. A photo of a page or of a card written
//! by hand, a photo of the dish on the table, some pasted text or the
//! address of a page is handed to a model that reads it, and what the
//! model says is put into the form for the cook to correct ([`scan`]).
//! The core writes the question and reads the answer; the app carries
//! both, straight to the model's provider and nowhere else. No recipe is
//! sent unless the user asks, and the key it is sent with is the user's
//! own, kept with the account's settings for recipes. Which models there
//! are to choose from is asked of the providers too ([`models`]).
//!
//! An ingredient is kept in its parts, how much of what, so that a recipe
//! for four can be shown for six ([`amounts`]). The steps are kept as
//! text, one line each: steps changed on two devices at once then merge
//! line by line, in their order.
//!
//! The photos a recipe was read from, and any others, are kept with it as
//! a book's photos are ([`crate::books`]): as they were taken, in chunks
//! beside the items.

use crate::books::TagCount;
use crate::client;
use crate::merge::Fields;
use crate::notes::{clean_tag, TRASHED};
use crate::replica::Content;
use crate::{Error, Replica, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub mod amounts;
pub mod models;
mod photos;
pub mod scan;
mod search;

pub use models::{Header, ListRequest, Provider};
pub use photos::{Photo, Role};
pub use scan::{ModelRequest, Picture, Scan, ScanStep, Scanned};
pub use search::{Field, Listing, Query, SavedView, Sort, TypedView};

const RECIPE: &str = "recipe";
/// The account's settings for recipes: one item, as the account's other settings are.
const SETTINGS: &str = "recipesettings";
/// On a photo: the id of the recipe it belongs to.
const OF: &str = "recipe";
const INGREDIENTS: &str = "ingredients";
const STEPS: &str = "steps";
const NUTRITION: &str = "nutrition";
const ORIGIN: &str = "origin";
/// On a recipe: the id of the photo that is shown for it.
const PICTURE: &str = "picture";

const TITLE_LENGTH: usize = 200;
const SOURCE_LENGTH: usize = 500;
/// The longest an ingredient's amount and its unit may each be.
const AMOUNT_LENGTH: usize = 40;
const NAME_LENGTH: usize = 200;
const STEP_LENGTH: usize = 4000;
/// The most ingredients, and the most steps, a recipe has.
const LINES: usize = 300;
const MOST_SERVINGS: u32 = 999;
/// A week and a bit: what cures and ferments takes days.
const MOST_MINUTES: u32 = 99_999;
const LANGUAGE_LENGTH: usize = 60;

/// Whether an item of this kind is the recipes app's.
pub(crate) fn is_theirs(kind: &str) -> bool {
    kind == RECIPE || kind == photos::PHOTO || kind == search::VIEW || kind == SETTINGS
}

/// The settings there are, by the names of their fields.
const OPENAI_KEY: &str = "openaiKey";
const SETTING_NAMES: [&str; 4] = ["key", OPENAI_KEY, "language", "model"];

/// The fields of which one value holds without anyone choosing when two
/// devices changed them at once: the settings. Which of two languages
/// set at the same time it is matters little; that no second copy of the
/// settings is kept does. A conflict copy holds everything its device
/// had, a key that the other device has just forgotten too.
pub(crate) fn later(kind: &str) -> &'static [&'static str] {
    if kind == SETTINGS {
        &SETTING_NAMES
    } else {
        &[]
    }
}

/// Whether an item of this kind keeps data in chunks on the server, as a
/// file does: a photo of a recipe.
pub(crate) fn holds_data(kind: &str) -> bool {
    kind == photos::PHOTO
}

/// Where a recipe came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Typed in.
    #[default]
    Typed,
    /// Read from a photo of a page or a card.
    Paper,
    /// Made up from a photo of the finished dish: a suggestion.
    Dish,
    /// Read from pasted text.
    Text,
    /// Read from a page on the web.
    Link,
}

impl Origin {
    fn named(name: &str) -> Origin {
        match name {
            "paper" => Origin::Paper,
            "dish" => Origin::Dish,
            "text" => Origin::Text,
            "link" => Origin::Link,
            _ => Origin::Typed,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Origin::Typed => "typed",
            Origin::Paper => "paper",
            Origin::Dish => "dish",
            Origin::Text => "text",
            Origin::Link => "link",
        }
    }
}

/// One line of what goes into a dish, or a heading over the lines after it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ingredient {
    /// Tells it from the recipe's other lines; empty for a new one.
    pub id: String,
    /// A heading, "For the dough", and no ingredient: `name` is its words.
    pub heading: bool,
    /// How much, as written: "250", "1/2", "2-3". Empty for "some".
    pub amount: String,
    /// "g", "cups", "tbsp"; empty for things that are counted.
    pub unit: String,
    pub name: String,
    /// What else is said of it: "finely chopped", "at room temperature".
    pub note: String,
}

/// What a serving holds, as far as anyone knows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nutrition {
    pub kcal: u32,
    /// Grams of protein, of carbohydrates and of fat.
    pub protein: u32,
    pub carbs: u32,
    pub fat: u32,
    /// Worked out by the model from the ingredients, not measured.
    pub estimated: bool,
}

impl Nutrition {
    fn said(self) -> bool {
        self.kcal > 0 || self.protein > 0 || self.carbs > 0 || self.fat > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    pub id: String,
    pub title: String,
    /// Where it is from: a book, a person, the address of a page. Empty when not said.
    pub source: String,
    /// How many it feeds as written, if that is said.
    pub servings: Option<u32>,
    /// Minutes of getting ready, and of cooking, where they are known.
    pub prep_minutes: Option<u32>,
    pub cook_minutes: Option<u32>,
    /// Both together, if either is known.
    pub total_minutes: Option<u32>,
    pub ingredients: Vec<Ingredient>,
    pub steps: Vec<String>,
    pub notes: String,
    pub tags: Vec<String>,
    /// What a serving holds, if that is said.
    pub nutrition: Option<Nutrition>,
    pub origin: Origin,
    /// The id of the photo that is shown for it; empty when it has none.
    pub picture: String,
    /// How many photos are kept with it.
    pub photos: usize,
    pub created_at: i64,
    pub updated_at: i64,
    /// Set on a conflict copy: the id of the recipe it collided with.
    pub conflict_of: Option<String>,
    /// Not yet on the server.
    pub unsent: bool,
    /// Set while the recipe is in the bin: when it was put there.
    pub trashed_at: Option<i64>,
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn number(fields: &Fields, name: &str) -> Option<u32> {
    fields.get(name).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0)
}

/// The ingredients as they are stored: a line of text each, in their order.
/// Text merges line by line and keeps the order of its lines, which a list
/// does not: a list merges as a set, and a line changed on one device
/// would leave its place, and the heading it stands under, for the end.
fn ingredient_lines(ingredients: &[Ingredient]) -> String {
    // Plain structs of strings: there is nothing in them JSON cannot say,
    // and JSON writes no line break into one.
    ingredients.iter().filter_map(|entry| serde_json::to_string(entry).ok()).map(|line| line + "\n").collect()
}

/// The ingredients a recipe's fields hold, each told from the others: two
/// devices each adding a line at once can leave two under one name.
fn ingredients_of(fields: &Fields) -> Vec<Ingredient> {
    let stored = fields.get(INGREDIENTS).and_then(Value::as_str).unwrap_or_default();
    let mut ingredients: Vec<Ingredient> = Vec::new();
    for mut entry in stored.lines().filter_map(|line| serde_json::from_str::<Ingredient>(line).ok()) {
        while entry.id.is_empty() || ingredients.iter().any(|known| known.id == entry.id) {
            entry.id.push('+');
        }
        ingredients.push(entry);
    }
    ingredients
}

fn steps_of(fields: &Fields) -> Vec<String> {
    let text = fields.get(STEPS).and_then(Value::as_str).unwrap_or_default();
    text.lines().map(str::trim).filter(|step| !step.is_empty()).map(String::from).collect()
}

impl Recipe {
    fn read(id: &str, content: &Content, unsent: bool, picture: String, photos: usize) -> Recipe {
        let fields = &content.fields;
        let string = |name: &str| fields.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        let (prep_minutes, cook_minutes) = (number(fields, "prep"), number(fields, "cook"));
        let tags = fields.get("tags").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let nutrition = fields.get(NUTRITION).cloned().and_then(|said| serde_json::from_value::<Nutrition>(said).ok());
        Recipe {
            id: id.into(),
            title: string("title"),
            source: string("source"),
            servings: number(fields, "servings"),
            prep_minutes,
            cook_minutes,
            total_minutes: Some(prep_minutes.unwrap_or(0).saturating_add(cook_minutes.unwrap_or(0)))
                .filter(|total| *total > 0),
            ingredients: ingredients_of(fields),
            steps: steps_of(fields),
            notes: string("notes"),
            tags: tags.iter().filter_map(Value::as_str).map(String::from).collect(),
            nutrition: nutrition.filter(|nutrition| nutrition.said()),
            origin: Origin::named(&string(ORIGIN)),
            picture,
            photos,
            created_at: content.created_at,
            updated_at: content.updated_at,
            conflict_of: content.conflict_of.clone(),
            unsent,
            trashed_at: fields.get(TRASHED).and_then(Value::as_i64),
        }
    }

    /// What was filled in for it.
    pub fn typed(&self) -> Typed {
        Typed {
            title: self.title.clone(),
            source: self.source.clone(),
            servings: self.servings,
            prep_minutes: self.prep_minutes,
            cook_minutes: self.cook_minutes,
            ingredients: self.ingredients.clone(),
            steps: self.steps.clone(),
            notes: self.notes.clone(),
            tags: self.tags.clone(),
            nutrition: self.nutrition,
            origin: Some(self.origin),
            untouched: Vec::new(),
        }
    }

    /// Whether every word of a search is somewhere in the recipe.
    fn has(&self, words: &[String]) -> bool {
        let mut all = vec![&self.title, &self.source, &self.notes];
        all.extend(&self.tags);
        all.extend(&self.steps);
        for ingredient in &self.ingredients {
            all.extend([&ingredient.name, &ingredient.note]);
        }
        let all = all.into_iter().map(|text| text.to_lowercase()).collect::<Vec<_>>().join("\n");
        words.iter().all(|word| all.contains(word))
    }
}

/// What a person fills in for a recipe.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Typed {
    pub title: String,
    pub source: String,
    /// How many it feeds; none, or 0, when that is not said.
    pub servings: Option<u32>,
    pub prep_minutes: Option<u32>,
    pub cook_minutes: Option<u32>,
    pub ingredients: Vec<Ingredient>,
    pub steps: Vec<String>,
    pub notes: String,
    pub tags: Vec<String>,
    pub nutrition: Option<Nutrition>,
    /// Where it came from. Said once, when the recipe is made: a recipe
    /// that is there keeps its own.
    pub origin: Option<Origin>,
    /// The fields the form left as it found them, by name ("title",
    /// "prepMinutes"). In a recipe that is there already they stay as they
    /// are now, whatever the form holds: what another device changed
    /// while the form was open is not put back. A new recipe has no use for it.
    pub untouched: Vec<String>,
}

/// What a form of a recipe can leave untouched.
pub const TYPED_FIELDS: [&str; 10] =
    ["title", "source", "servings", "prepMinutes", "cookMinutes", "ingredients", "steps", "notes", "tags", "nutrition"];

fn too_long(what: &str, most: usize) -> Error {
    Error::Refused(format!("{what} takes {most} letters at most"))
}

/// The ingredients as typed, tidied: empty lines left out, each line told
/// from the others.
fn tidy_ingredients(typed: &[Ingredient]) -> Result<Vec<Ingredient>> {
    let mut ingredients: Vec<Ingredient> = Vec::new();
    for entry in typed {
        let (amount, unit) = (one_line(&entry.amount), one_line(&entry.unit));
        let (name, note) = (one_line(&entry.name), one_line(&entry.note));
        if name.is_empty() {
            if entry.heading || (amount.is_empty() && unit.is_empty() && note.is_empty()) {
                continue;
            }
            return Err(Error::Refused("an ingredient needs a name".into()));
        }
        if amount.chars().count() > AMOUNT_LENGTH || unit.chars().count() > AMOUNT_LENGTH {
            return Err(too_long("an amount, and a unit,", AMOUNT_LENGTH));
        }
        if name.chars().count() > NAME_LENGTH || note.chars().count() > NAME_LENGTH {
            return Err(too_long("an ingredient", NAME_LENGTH));
        }
        // A new line takes a name no other line has, those further down
        // too: a line that is there keeps its name, and so stays the same
        // line of text, whatever is put in before it.
        let mut id = one_line(&entry.id);
        let mut at = ingredients.len();
        while id.is_empty() || ingredients.iter().any(|known| known.id == id) {
            id = format!("i{at}");
            at += 1;
            if typed.iter().any(|other| one_line(&other.id) == id) {
                id.clear();
            }
        }
        ingredients.push(if entry.heading {
            Ingredient { id, heading: true, name, ..Ingredient::default() }
        } else {
            Ingredient { id, heading: false, amount, unit, name, note }
        });
    }
    if ingredients.len() > LINES {
        return Err(Error::Refused(format!("a recipe has {LINES} ingredients at most")));
    }
    Ok(ingredients)
}

impl Typed {
    /// Tidied, as it is stored: no spaces around, no empty lines, no tag
    /// twice. The fields named in `untouched` are not looked at: they are
    /// not written either.
    fn tidy(&self, untouched: &[String]) -> Result<Typed> {
        let touched = |name: &str| !untouched.iter().any(|field| field == name);
        let title = one_line(&self.title);
        if touched("title") && title.is_empty() {
            return Err(Error::Refused("a recipe needs a title".into()));
        }
        if touched("title") && title.chars().count() > TITLE_LENGTH {
            return Err(too_long("a title", TITLE_LENGTH));
        }
        let source = one_line(&self.source);
        if touched("source") && source.chars().count() > SOURCE_LENGTH {
            return Err(too_long("where a recipe is from", SOURCE_LENGTH));
        }
        let servings = self.servings.filter(|servings| *servings > 0);
        if touched("servings") && servings.is_some_and(|servings| servings > MOST_SERVINGS) {
            return Err(Error::Refused(format!("a recipe feeds {MOST_SERVINGS} at most")));
        }
        let minutes = |name: &str, typed: Option<u32>| {
            let minutes = typed.filter(|minutes| *minutes > 0);
            if touched(name) && minutes.is_some_and(|minutes| minutes > MOST_MINUTES) {
                return Err(Error::Refused(format!("a recipe takes {MOST_MINUTES} minutes at most")));
            }
            Ok(minutes)
        };
        let mut steps = Vec::new();
        if touched("steps") {
            steps = self.steps.iter().map(|step| one_line(step)).filter(|step| !step.is_empty()).collect();
            if steps.len() > LINES {
                return Err(Error::Refused(format!("a recipe has {LINES} steps at most")));
            }
            if steps.iter().any(|step| step.chars().count() > STEP_LENGTH) {
                return Err(too_long("a step", STEP_LENGTH));
            }
        }
        let mut tags: Vec<String> = Vec::new();
        for tag in self.tags.iter().map(|tag| clean_tag(tag)).filter(|tag| !tag.is_empty()) {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        let nutrition = self.nutrition.filter(|nutrition| nutrition.said());
        let much = |nutrition: &Nutrition| {
            [nutrition.kcal, nutrition.protein, nutrition.carbs, nutrition.fat].iter().any(|n| *n > 100_000)
        };
        if touched("nutrition") && nutrition.as_ref().is_some_and(much) {
            return Err(Error::Refused("a serving does not hold that much".into()));
        }
        Ok(Typed {
            title,
            source,
            servings,
            prep_minutes: minutes("prepMinutes", self.prep_minutes)?,
            cook_minutes: minutes("cookMinutes", self.cook_minutes)?,
            ingredients: if touched("ingredients") { tidy_ingredients(&self.ingredients)? } else { Vec::new() },
            steps,
            notes: self.notes.trim_end().into(),
            tags,
            nutrition,
            origin: self.origin,
            untouched: untouched.to_vec(),
        })
    }

    /// Writes what was filled in over what the recipe holds, but for the
    /// fields that were left untouched.
    fn write(&self, fields: &mut Fields) {
        let touched = |name: &str| !self.untouched.iter().any(|field| field == name);
        for (name, value) in [("title", &self.title), ("source", &self.source), ("notes", &self.notes)] {
            if touched(name) {
                fields.insert(name.into(), value.clone().into());
            }
        }
        for (typed, name, value) in [
            ("servings", "servings", self.servings),
            ("prepMinutes", "prep", self.prep_minutes),
            ("cookMinutes", "cook", self.cook_minutes),
        ] {
            if !touched(typed) {
                continue;
            }
            match value {
                Some(value) => fields.insert(name.into(), value.into()),
                None => fields.remove(name),
            };
        }
        // Once there, a field stays, empty or not: two devices changing it
        // at once then merge line by line, or entry by entry.
        if touched("ingredients") {
            fields.insert(INGREDIENTS.into(), ingredient_lines(&self.ingredients).into());
        }
        if touched("tags") {
            fields.insert("tags".into(), self.tags.clone().into());
        }
        // One step a line: text merges line by line, and keeps its order.
        if touched("steps") {
            fields.insert(STEPS.into(), self.steps.join("\n").into());
        }
        if touched("nutrition") {
            match self.nutrition.and_then(|nutrition| serde_json::to_value(nutrition).ok()) {
                Some(nutrition) => fields.insert(NUTRITION.into(), nutrition),
                None => fields.remove(NUTRITION),
            };
        }
    }
}

/// How many recipes there are, and what else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    /// The recipes that are not in the bin.
    pub recipes: usize,
    /// Their photos.
    pub photos: usize,
    /// The recipes in the bin.
    pub binned: usize,
}

/// The field a provider's key is kept in.
fn key_field(provider: Provider) -> &'static str {
    match provider {
        // Keep the original Claude field so existing accounts need no migration.
        Provider::Anthropic => "key",
        Provider::OpenAi => OPENAI_KEY,
    }
}
const LANGUAGE: &str = "English";

/// The account's settings for recipes, the same on every device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// The language every recipe that is read is written down in, in the
    /// user's own words: "English", "Deutsch".
    pub language: String,
    /// The model that reads. It determines both the endpoint and the key.
    pub model: String,
    /// Whether it can still be used, as far as this device knows. Where
    /// it cannot, nothing is read until another is chosen.
    pub model_available: bool,
    /// Whether a key is kept. The key itself is not handed out: it is for
    /// [`Replica::scan_request`] alone.
    pub has_key: bool,
    /// How the key ends, to tell it from another: "…x4Qa". Empty without one.
    pub key_ending: String,
}

/// A recipe as a copy of all recipes holds it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedRecipe {
    id: String,
    title: String,
    source: String,
    servings: Option<u32>,
    prep_minutes: Option<u32>,
    cook_minutes: Option<u32>,
    ingredients: Vec<ExportedIngredient>,
    steps: Vec<String>,
    notes: String,
    tags: Vec<String>,
    nutrition: Option<Nutrition>,
    origin: Origin,
    created: String,
    updated: String,
}

#[derive(Serialize)]
struct ExportedIngredient {
    heading: bool,
    amount: String,
    unit: String,
    name: String,
    note: String,
}

#[derive(Serialize)]
struct ExportedView {
    id: String,
    name: String,
    search: String,
    query: Option<Query>,
    sort: Sort,
    descending: bool,
}

#[derive(Serialize)]
struct Exported {
    format: &'static str,
    version: u32,
    recipes: Vec<ExportedRecipe>,
    /// The saved searches.
    views: Vec<ExportedView>,
}

impl Replica {
    /// All of them, the bin's too, each with the photo that is shown for
    /// it and how many photos are kept with it.
    fn every_recipe(&self) -> Vec<Recipe> {
        // Of each recipe: its photos, the earliest first; a photo of the
        // dish before one of a page.
        let mut photos: HashMap<&str, Vec<(bool, i64, &str)>> = HashMap::new();
        for (id, content, _) in self.live_items().filter(|(_, content, _)| content.kind == photos::PHOTO) {
            let Some(recipe) = content.fields.get(OF).and_then(Value::as_str) else { continue };
            let page = Role::of(&content.fields) != Role::Dish;
            photos.entry(recipe).or_default().push((page, content.created_at, id));
        }
        self.live_items()
            .filter(|(_, content, _)| content.kind == RECIPE)
            .map(|(id, content, unsent)| {
                let theirs = photos.get(id).map(Vec::as_slice).unwrap_or_default();
                let chosen = content.fields.get(PICTURE).and_then(Value::as_str);
                let chosen = chosen.filter(|chosen| theirs.iter().any(|(_, _, photo)| photo == chosen));
                let picture = chosen.or_else(|| theirs.iter().min().map(|(_, _, photo)| *photo));
                Recipe::read(id, content, unsent, picture.unwrap_or_default().into(), theirs.len())
            })
            .collect()
    }

    fn recipe_fields(&self, id: &str) -> Result<Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == RECIPE);
        item.map(|(_, content, _)| content.fields.clone()).ok_or(Error::NotFound(id.into()))
    }

    pub fn recipe(&self, id: &str) -> Option<Recipe> {
        self.every_recipe().into_iter().find(|recipe| recipe.id == id)
    }

    /// The recipes that are not in the bin, by title: with `tag`, those
    /// that carry it; with `text`, those with every word of it somewhere
    /// in them.
    pub fn recipes(&self, tag: &str, text: &str) -> Vec<Recipe> {
        self.list_recipes(&Listing { tag: tag.into(), text: text.into(), ..Listing::default() })
    }

    /// The recipes in the bin, the most recently binned first.
    pub fn recipe_bin(&self) -> Vec<Recipe> {
        let mut bin: Vec<Recipe> =
            self.every_recipe().into_iter().filter(|recipe| recipe.trashed_at.is_some()).collect();
        bin.sort_by_key(|recipe| std::cmp::Reverse(recipe.trashed_at));
        bin
    }

    pub fn recipe_counts(&self) -> Counts {
        let mut counts = Counts::default();
        for recipe in self.every_recipe() {
            match recipe.trashed_at {
                Some(_) => counts.binned += 1,
                None => counts.recipes += 1,
            }
        }
        counts.photos = self.recipe_photos().len();
        counts
    }

    /// The tags the recipes that are not in the bin carry, by name, each
    /// with how many carry it.
    pub fn recipe_tags(&self) -> Vec<TagCount> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for recipe in self.every_recipe().into_iter().filter(|recipe| recipe.trashed_at.is_none()) {
            for tag in recipe.tags {
                *counts.entry(tag).or_default() += 1;
            }
        }
        counts.into_iter().map(|(tag, count)| TagCount { tag, count }).collect()
    }

    /// Writes a recipe: a new one without `id`, else that one changed.
    /// Fields a later version of an app may have added are kept, and so
    /// are those the form says it left untouched (`Typed::untouched`).
    /// Says which recipe it is.
    pub fn save_recipe(&mut self, id: Option<&str>, typed: &Typed, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => self.recipe_fields(id)?,
            None => Fields::new(),
        };
        // A new recipe has every field to write.
        let untouched: &[String] = if id.is_some() { &typed.untouched } else { &[] };
        let typed = typed.tidy(untouched)?;
        typed.write(&mut fields);
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => {
                if let Some(origin) = typed.origin.filter(|origin| *origin != Origin::Typed) {
                    fields.insert(ORIGIN.into(), origin.name().into());
                }
                self.create(RECIPE, fields, now)
            }
        }
    }

    /// A recipe's ingredients as they are for `servings` people: every
    /// amount changed from what the recipe was written for. A recipe that
    /// does not say how many it feeds is taken to be written for one, so
    /// that `2` is twice of everything.
    pub fn recipe_ingredients(&self, id: &str, servings: u32) -> Result<Vec<Ingredient>> {
        let recipe = self.recipe(id).ok_or(Error::NotFound(id.into()))?;
        let from = recipe.servings.unwrap_or(1);
        let scaled = |mut ingredient: Ingredient| {
            ingredient.amount = amounts::scaled(&ingredient.amount, from, servings);
            ingredient
        };
        Ok(recipe.ingredients.into_iter().map(scaled).collect())
    }

    /// Says which of a recipe's photos is shown for it.
    pub fn set_recipe_picture(&mut self, id: &str, photo: &str, now: i64) -> Result<()> {
        let mut fields = self.recipe_fields(id)?;
        if !self.recipe_photos_of(id).iter().any(|known| known.id == photo) {
            return Err(Error::NotFound(photo.into()));
        }
        fields.insert(PICTURE.into(), photo.into());
        self.update(id, fields, now).map(|_| ())
    }

    /// Deleting a recipe puts it in the bin, on every device; it stays
    /// there until it is restored or the bin is emptied. Its photos go
    /// where it goes.
    pub fn trash_recipe(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.recipe_fields(id)?;
        fields.insert(TRASHED.into(), now.into());
        self.update(id, fields, now).map(|_| ())
    }

    /// Takes a recipe back out of the bin.
    pub fn restore_recipe(&mut self, id: &str, now: i64) -> Result<()> {
        let mut fields = self.recipe_fields(id)?;
        fields.remove(TRASHED);
        self.update(id, fields, now).map(|_| ())
    }

    /// Deletes for good the recipes in the bin, with their photos. Says
    /// how many recipes went. The other apps' bins are not touched.
    ///
    /// What the server keeps of the photos goes once it has taken the
    /// deletions: see [`Replica::file_removals`].
    pub fn empty_recipe_bin(&mut self, now: i64) -> Result<usize> {
        let recipes = self.recipe_bin();
        for recipe in &recipes {
            for photo in self.recipe_photos_of(&recipe.id) {
                self.delete_for_good(&photo.id, now)?;
            }
            self.delete(&recipe.id, now)?;
        }
        self.drop_lost_recipe_parts(now)?;
        Ok(recipes.len())
    }

    /// Deletes for good the photos of recipes that were deleted for good
    /// on another device while this one still added to them: they show
    /// nowhere, and their chunks would stay on the server. Says how many
    /// went. Call it after a sync, and with the bin's emptying.
    ///
    /// Only what this device has seen counts, as with a book's photos
    /// ([`Replica::drop_lost_book_parts`]): a recipe that is merely not
    /// here yet is no reason.
    pub fn drop_lost_recipe_parts(&mut self, now: i64) -> Result<usize> {
        let lost: Vec<String> = self
            .live_items()
            .filter(|(_, content, _)| content.kind == photos::PHOTO)
            .filter(|(_, content, _)| {
                content.fields.get(OF).and_then(Value::as_str).is_some_and(|recipe| self.seen_deleted(recipe))
            })
            .map(|(id, _, _)| id.to_string())
            .collect();
        for id in &lost {
            self.delete_for_good(id, now)?;
        }
        Ok(lost.len())
    }

    // ---- settings ----

    /// The settings are one encrypted item, synced like a note. Two devices
    /// that each set something before they first met have each made one,
    /// and both stay: these are all of them, the oldest first.
    fn recipe_settings_items(&self) -> Vec<(&str, &Content)> {
        let mut items: Vec<(&str, &Content)> = self
            .live_items()
            .filter(|(_, content, _)| content.kind == SETTINGS)
            .map(|(id, content, _)| (id, content))
            .collect();
        items.sort_by(|(a, one), (b, other)| one.created_at.cmp(&other.created_at).then_with(|| a.cmp(b)));
        items
    }

    /// What a setting is: what the oldest item that says anything of it
    /// says. A language set on one device and a key set on another are
    /// both set; and a key that is kept in any item is one that is used
    /// and shown, never one that waits unseen behind an item without.
    ///
    /// An item only ever holds what was set on it ([`Self::set_recipe_setting`]),
    /// so what is read here is what somebody set, and nothing older.
    fn recipe_setting(&self, name: &str) -> String {
        let items = self.recipe_settings_items();
        let said = items.iter().filter_map(|(_, content)| content.fields.get(name).and_then(Value::as_str));
        said.into_iter().find(|said| !said.is_empty()).unwrap_or_default().to_string()
    }

    /// The model that was chosen, whether or not this device knows it:
    /// another device may have a newer list. Without a choice, the default.
    fn recipe_model(&self) -> String {
        let model = self.recipe_setting("model");
        if model.is_empty() {
            models::DEFAULT.into()
        } else {
            model
        }
    }

    /// Settings default to English, Claude Opus and no API keys.
    pub fn recipe_settings(&self) -> Settings {
        let language = self.recipe_setting("language");
        let model = self.recipe_model();
        let key = self.recipe_setting(key_field(Provider::of(&model)));
        let ending: Vec<char> = key.chars().rev().take(4).collect();
        Settings {
            language: if language.is_empty() { LANGUAGE.into() } else { language },
            model_available: self.recipe_model_available(&model),
            model,
            has_key: !key.is_empty(),
            // Of a key too short to be one, nothing is shown.
            key_ending: if key.chars().count() >= 12 { ending.into_iter().rev().collect() } else { String::new() },
        }
    }

    /// Sets one setting, and nothing but it: in every item that says
    /// anything of it, so that a key that is forgotten is kept in none of
    /// them, and else in the oldest.
    ///
    /// Nothing is carried from one item to another, and no item is given
    /// a setting again that it has: what one device writes while another
    /// forgets the key says nothing of the key, and so cannot bring it
    /// back. Changed on two devices at once, a setting is one of the two
    /// ([`later`]), and what was set against a key being forgotten is
    /// only ever a key that somebody typed.
    fn set_recipe_setting(&mut self, name: &str, value: &str, now: i64) -> Result<()> {
        let items = self.recipe_settings_items();
        let saying: Vec<&(&str, &Content)> =
            items.iter().filter(|(_, content)| content.fields.contains_key(name)).collect();
        let written: Vec<(String, Fields)> = if saying.is_empty() { items.iter().take(1).collect() } else { saying }
            .into_iter()
            .filter(|(_, content)| content.fields.get(name).and_then(Value::as_str) != Some(value))
            .map(|(id, content)| (id.to_string(), content.fields.clone()))
            .collect();
        if items.is_empty() {
            self.create(SETTINGS, [(name.to_string(), Value::from(value))].into_iter().collect(), now)?;
        }
        for (id, mut fields) in written {
            fields.insert(name.into(), value.into());
            self.update(&id, fields, now)?;
        }
        Ok(())
    }

    /// Says which language recipes are written down in when they are read.
    pub fn set_recipe_language(&mut self, language: &str, now: i64) -> Result<()> {
        let language = one_line(language);
        if language.is_empty() || language.chars().count() > LANGUAGE_LENGTH {
            return Err(Error::Refused(format!("a language is named, in {LANGUAGE_LENGTH} letters at most")));
        }
        self.set_recipe_setting("language", &language, now)
    }

    /// Says which model reads: one of [`Replica::recipe_models`], or what a
    /// provider begins with ([`Replica::default_recipe_model`]).
    pub fn set_recipe_model(&mut self, model: &str, now: i64) -> Result<()> {
        let begins = self.default_recipe_model(Provider::of(model));
        if model != begins && !self.recipe_models().iter().any(|known| known.id == model) {
            return Err(Error::Refused("that is none of the models a recipe can be read by".into()));
        }
        self.set_recipe_setting("model", model, now)
    }

    /// Keeps the key recipes are read with, or forgets it when it is
    /// empty. It is kept as everything of the account is: encrypted, and
    /// on the account's devices alone.
    pub fn set_recipe_key(&mut self, key: &str, now: i64) -> Result<()> {
        let key = key.trim();
        // A key goes into a header: one line of plain letters, and not a book.
        if key.len() > 400 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Refused("that is no API key: one is a single line without spaces".into()));
        }
        let field = key_field(Provider::of(&self.recipe_model()));
        if field == OPENAI_KEY && key.starts_with("sk-ant-") {
            return Err(Error::Refused("this looks like a Claude key. Choose Claude or enter an OpenAI key".into()));
        }
        if field != OPENAI_KEY && key.starts_with("sk-") && !key.starts_with("sk-ant-") {
            return Err(Error::Refused("this looks like an OpenAI key. Choose ChatGPT or enter a Claude key".into()));
        }
        self.set_recipe_setting(field, key, now)
    }

    // ---- reading a recipe ----

    /// What to send to have a recipe read: see [`scan::request`]. It
    /// carries the account's key, and goes to the model's provider alone.
    /// `browser` says that a web page sends it.
    pub fn scan_request(&self, scan: &Scan, browser: bool) -> Result<ModelRequest> {
        let settings = self.recipe_settings();
        if !settings.model_available {
            let name = self.recipe_model_name(&settings.model);
            return Err(Error::Refused(format!("{name} is no longer available. Choose another model in the settings")));
        }
        let key = self.recipe_setting(key_field(Provider::of(&settings.model)));
        let stand_in = self.recipe_models().iter().any(|known| known.id == settings.model && known.stand_in);
        scan::request(&key, &settings.model, stand_in, &settings.language, scan, browser)
    }

    // ---- a copy of everything, and what a sync did ----

    /// Every recipe that is not in the bin as JSON, by title. Photos are
    /// left out, and so is the key. Nothing in it is encrypted.
    pub fn export_recipes_json(&self) -> String {
        let recipes = self
            .recipes("", "")
            .into_iter()
            .map(|recipe| ExportedRecipe {
                id: recipe.id,
                title: recipe.title,
                source: recipe.source,
                servings: recipe.servings,
                prep_minutes: recipe.prep_minutes,
                cook_minutes: recipe.cook_minutes,
                ingredients: recipe
                    .ingredients
                    .into_iter()
                    .map(|ingredient| ExportedIngredient {
                        heading: ingredient.heading,
                        amount: ingredient.amount,
                        unit: ingredient.unit,
                        name: ingredient.name,
                        note: ingredient.note,
                    })
                    .collect(),
                steps: recipe.steps,
                notes: recipe.notes,
                tags: recipe.tags,
                nutrition: recipe.nutrition,
                origin: recipe.origin,
                created: crate::export::iso(recipe.created_at),
                updated: crate::export::iso(recipe.updated_at),
            })
            .collect();
        let views = self
            .recipe_views()
            .into_iter()
            .map(|view| ExportedView {
                id: view.id,
                name: view.name,
                search: view.description,
                query: view.query,
                sort: view.sort,
                descending: view.descending,
            })
            .collect();
        let exported = Exported { format: "myrecipes", version: 1, recipes, views };
        // Plain structs of strings and numbers: there is nothing in them JSON cannot say.
        serde_json::to_string_pretty(&exported).unwrap_or_default() + "\n"
    }

    /// What to tell the user of the recipes about a sync; empty when nothing.
    pub fn recipe_sync_notice(&self, outcome: &crate::SyncOutcome) -> String {
        let kind =
            |id: &String| self.live_items().find(|(other, _, _)| other == id).map(|(_, content, _)| &content.kind);
        let shown = |id: &String| kind(id).is_some_and(|kind| kind == RECIPE);
        let ours = |id: &String| kind(id).is_some_and(|kind| is_theirs(kind));
        if outcome.conflicts.iter().any(|c| shown(&c.id) || shown(&c.copy_id)) {
            "A recipe was changed on two devices at once. Both versions were kept; look for “Conflict copy”.".into()
        } else if outcome.refused.iter().any(ours) {
            "The server offered a deletion or an older version of a recipe that did not come from your devices. Your version was kept.".into()
        } else {
            crate::notes::rolled_back_notice(outcome)
        }
    }
}

/// Reads the model's answer to [`Replica::scan_request`]: see [`scan::read`].
pub fn read_scan(request: &ModelRequest, response: &client::Response) -> client::Result<ScanStep> {
    scan::read(request, response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::testing::MemoryServer;
    use serde_json::json;

    fn typed(title: &str) -> Typed {
        Typed { title: title.into(), ..Typed::default() }
    }

    fn line(amount: &str, unit: &str, name: &str) -> Ingredient {
        Ingredient { amount: amount.into(), unit: unit.into(), name: name.into(), ..Ingredient::default() }
    }

    fn heading(name: &str) -> Ingredient {
        Ingredient { heading: true, name: name.into(), ..Ingredient::default() }
    }

    fn refused<T: std::fmt::Debug>(result: Result<T>) -> String {
        match result {
            Err(Error::Refused(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn sync(replica: &mut Replica, server: &mut MemoryServer) {
        loop {
            let request = replica.begin_sync().unwrap();
            if !replica.finish_sync(&server.sync(&request)).unwrap().more {
                return;
            }
        }
    }

    fn pancakes() -> Typed {
        Typed {
            title: "  Pancakes ".into(),
            source: "Grandma".into(),
            servings: Some(4),
            prep_minutes: Some(10),
            cook_minutes: Some(20),
            ingredients: vec![
                heading("Batter"),
                line("250", "g", "flour"),
                line("2", "", "eggs"),
                line(" 1/2 ", "l", " milk "),
                line("", "", ""),
                Ingredient { name: "salt".into(), note: "a pinch".into(), ..Ingredient::default() },
            ],
            steps: vec!["Mix everything.\nLet it rest.".into(), "  ".into(), "Fry in butter.".into()],
            notes: "Good with jam.\n".into(),
            tags: vec!["Breakfast".into(), "#sweet".into(), "breakfast".into()],
            nutrition: Some(Nutrition { kcal: 320, protein: 9, carbs: 45, fat: 11, estimated: true }),
            origin: Some(Origin::Paper),
            untouched: Vec::new(),
        }
    }

    #[test]
    fn a_recipe_is_kept_as_it_was_filled_in() {
        let mut replica = Replica::new([7; 32]);
        let id = replica.save_recipe(None, &pancakes(), 5).unwrap();
        let recipe = replica.recipe(&id).unwrap();
        assert_eq!((recipe.title.as_str(), recipe.source.as_str()), ("Pancakes", "Grandma"));
        assert_eq!((recipe.servings, recipe.prep_minutes, recipe.cook_minutes), (Some(4), Some(10), Some(20)));
        assert_eq!(recipe.total_minutes, Some(30));
        let names: Vec<&str> = recipe.ingredients.iter().map(|ingredient| ingredient.name.as_str()).collect();
        assert_eq!(names, ["Batter", "flour", "eggs", "milk", "salt"]);
        assert!(recipe.ingredients[0].heading && !recipe.ingredients[1].heading);
        assert_eq!((recipe.ingredients[3].amount.as_str(), recipe.ingredients[3].unit.as_str()), ("1/2", "l"));
        // Every line is told from the others.
        let mut ids: Vec<&str> = recipe.ingredients.iter().map(|ingredient| ingredient.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 5);
        // A step is one line, and an empty one is none.
        assert_eq!(recipe.steps, ["Mix everything. Let it rest.", "Fry in butter."]);
        assert_eq!(recipe.notes, "Good with jam.");
        assert_eq!(recipe.tags, ["breakfast", "sweet"]);
        assert_eq!(recipe.nutrition.unwrap().kcal, 320);
        assert_eq!(recipe.origin, Origin::Paper);
        assert_eq!((recipe.created_at, recipe.photos, recipe.picture.as_str()), (5, 0, ""));
        // What it was filled in with comes back out of it.
        assert_eq!(recipe.typed().tidy(&[]).unwrap(), recipe.typed());
    }

    #[test]
    fn what_makes_no_recipe_is_refused() {
        let mut replica = Replica::new([7; 32]);
        assert!(refused(replica.save_recipe(None, &typed("  "), 1)).contains("title"));
        let nameless = Typed { ingredients: vec![line("2", "kg", "")], ..typed("Soup") };
        assert!(refused(replica.save_recipe(None, &nameless, 1)).contains("needs a name"));
        let crowd = Typed { servings: Some(5000), ..typed("Soup") };
        assert!(refused(replica.save_recipe(None, &crowd, 1)).contains("999"));
        let slow = Typed { cook_minutes: Some(1_000_000), ..typed("Soup") };
        assert!(refused(replica.save_recipe(None, &slow, 1)).contains("minutes"));
        let long = Typed { steps: vec!["x".repeat(STEP_LENGTH + 1)], ..typed("Soup") };
        assert!(refused(replica.save_recipe(None, &long, 1)).contains("step"));
        assert!(matches!(replica.save_recipe(Some("nothing"), &typed("Soup"), 1), Err(Error::NotFound(_))));
        // Nothing of all that was kept.
        assert_eq!(replica.recipe_counts(), Counts::default());
        // What says nothing is left out, not refused.
        let empty = Typed { servings: Some(0), nutrition: Some(Nutrition::default()), ..typed("Soup") };
        let id = replica.save_recipe(None, &empty, 1).unwrap();
        let soup = replica.recipe(&id).unwrap();
        assert_eq!((soup.servings, soup.nutrition, soup.total_minutes, soup.origin), (None, None, None, Origin::Typed));
    }

    #[test]
    fn a_form_writes_only_what_it_changed() {
        let mut replica = Replica::new([7; 32]);
        let id = replica.save_recipe(None, &pancakes(), 1).unwrap();
        // The form was opened, and another device then changed the title and the steps.
        let mut form = replica.recipe(&id).unwrap().typed();
        let elsewhere =
            Typed { title: "Crêpes".into(), steps: vec!["Whisk.".into()], ..replica.recipe(&id).unwrap().typed() };
        replica.save_recipe(Some(&id), &elsewhere, 2).unwrap();
        // The form changed the notes alone, and says so.
        form.notes = "Better with sugar.".into();
        form.origin = Some(Origin::Dish);
        form.untouched = TYPED_FIELDS.iter().filter(|name| **name != "notes").map(|name| name.to_string()).collect();
        replica.save_recipe(Some(&id), &form, 3).unwrap();
        let recipe = replica.recipe(&id).unwrap();
        assert_eq!((recipe.title.as_str(), recipe.notes.as_str()), ("Crêpes", "Better with sugar."));
        assert_eq!(recipe.steps, ["Whisk."]);
        // Where it came from is said once.
        assert_eq!(recipe.origin, Origin::Paper);
        // What a later version of the app stored in it stays.
        let mut fields = replica.recipe_fields(&id).unwrap();
        fields.insert("difficulty".into(), "easy".into());
        replica.update(&id, fields, 4).unwrap();
        replica.save_recipe(Some(&id), &typed("Galettes"), 5).unwrap();
        assert_eq!(replica.recipe_fields(&id).unwrap().get("difficulty"), Some(&json!("easy")));
        assert_eq!(replica.recipe(&id).unwrap().steps, Vec::<String>::new());
    }

    #[test]
    fn ingredients_are_shown_for_more_or_fewer() {
        let mut replica = Replica::new([7; 32]);
        let id = replica.save_recipe(None, &pancakes(), 1).unwrap();
        let amounts = |replica: &Replica, servings| {
            let shown = replica.recipe_ingredients(&id, servings).unwrap();
            shown.into_iter().map(|ingredient| ingredient.amount).collect::<Vec<_>>()
        };
        assert_eq!(amounts(&replica, 4), ["", "250", "2", "1/2", ""]);
        assert_eq!(amounts(&replica, 6), ["", "375", "3", "¾", ""]);
        assert_eq!(amounts(&replica, 2), ["", "125", "1", "¼", ""]);
        // A recipe that does not say how many it feeds is written for one.
        let plain = Typed { servings: None, ..replica.recipe(&id).unwrap().typed() };
        replica.save_recipe(Some(&id), &plain, 2).unwrap();
        assert_eq!(amounts(&replica, 2), ["", "500", "4", "1", ""]);
        assert!(matches!(replica.recipe_ingredients("nothing", 2), Err(Error::NotFound(_))));
    }

    #[test]
    fn the_bin_holds_recipes_until_it_is_emptied() {
        let mut replica = Replica::new([7; 32]);
        let soup = replica.save_recipe(None, &typed("Soup"), 1).unwrap();
        let stew = replica.save_recipe(None, &Typed { tags: vec!["winter".into()], ..typed("Stew") }, 2).unwrap();
        replica.trash_recipe(&soup, 3).unwrap();
        let titles = |recipes: Vec<Recipe>| recipes.into_iter().map(|recipe| recipe.title).collect::<Vec<_>>();
        assert_eq!(titles(replica.recipes("", "")), ["Stew"]);
        assert_eq!(titles(replica.recipe_bin()), ["Soup"]);
        assert_eq!(replica.recipe_counts(), Counts { recipes: 1, photos: 0, binned: 1 });
        assert_eq!(replica.recipe_tags(), [TagCount { tag: "winter".into(), count: 1 }]);
        replica.restore_recipe(&soup, 4).unwrap();
        assert_eq!(titles(replica.recipes("", "")), ["Soup", "Stew"]);
        replica.trash_recipe(&stew, 5).unwrap();
        assert_eq!(replica.empty_recipe_bin(6).unwrap(), 1);
        assert!(replica.recipe(&stew).is_none());
        assert_eq!(replica.recipe_counts(), Counts { recipes: 1, photos: 0, binned: 0 });
    }

    #[test]
    fn steps_changed_on_two_devices_merge_in_their_order() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        let steps = |steps: &[&str]| steps.iter().map(|step| step.to_string()).collect::<Vec<_>>();
        let recipe = Typed { steps: steps(&["Chop.", "Fry.", "Simmer.", "Serve."]), ..typed("Stew") };
        let id = phone.save_recipe(None, &recipe, 1).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);

        let first = Typed { steps: steps(&["Chop finely.", "Fry.", "Simmer.", "Serve."]), ..recipe.clone() };
        phone.save_recipe(Some(&id), &first, 2).unwrap();
        let last = Typed {
            steps: steps(&["Chop.", "Fry.", "Simmer.", "Season.", "Serve."]),
            ingredients: vec![line("1", "", "onion")],
            ..recipe.clone()
        };
        laptop.save_recipe(Some(&id), &last, 3).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        for replica in [&phone, &laptop] {
            let merged = replica.recipe(&id).unwrap();
            assert_eq!(merged.steps, ["Chop finely.", "Fry.", "Simmer.", "Season.", "Serve."]);
            assert_eq!(merged.ingredients.len(), 1);
            assert!(merged.conflict_of.is_none());
        }
    }

    #[test]
    fn ingredients_changed_on_two_devices_keep_their_places() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        let lines = |flour: &str, apples: &str| {
            vec![heading("Dough"), line(flour, "g", "flour"), heading("Filling"), line(apples, "", "apples")]
        };
        let id = phone.save_recipe(None, &Typed { ingredients: lines("250", "4"), ..typed("Pie") }, 1).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);

        // Each device sends back the lines as it has them, with their names.
        let changed = |replica: &Replica, at: usize, amount: &str| {
            let mut ingredients = replica.recipe(&id).unwrap().ingredients;
            ingredients[at].amount = amount.into();
            Typed { ingredients, ..typed("Pie") }
        };
        phone.save_recipe(Some(&id), &changed(&phone, 1, "300"), 2).unwrap();
        laptop.save_recipe(Some(&id), &changed(&laptop, 3, "6"), 3).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        for replica in [&phone, &laptop] {
            let merged = replica.recipe(&id).unwrap();
            let shown: Vec<(bool, &str, &str)> = merged
                .ingredients
                .iter()
                .map(|line| (line.heading, line.amount.as_str(), line.name.as_str()))
                .collect();
            // The flour is still the dough's, and the apples the filling's.
            assert_eq!(
                shown,
                [(true, "", "Dough"), (false, "300", "flour"), (true, "", "Filling"), (false, "6", "apples")]
            );
            assert!(merged.conflict_of.is_none());
            assert_eq!(replica.recipes("", "").len(), 1);
        }

        // The same line changed on both is no line to choose for anyone: both recipes are kept.
        phone.save_recipe(Some(&id), &changed(&phone, 1, "350"), 4).unwrap();
        laptop.save_recipe(Some(&id), &changed(&laptop, 1, "400"), 5).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        for replica in [&phone, &laptop] {
            let recipes = replica.recipes("", "");
            assert_eq!(recipes.len(), 2);
            let mut flour: Vec<&str> = recipes.iter().map(|recipe| recipe.ingredients[1].amount.as_str()).collect();
            flour.sort_unstable();
            assert_eq!(flour, ["350", "400"]);
            // In both, every line is where it was.
            for recipe in &recipes {
                let names: Vec<&str> = recipe.ingredients.iter().map(|line| line.name.as_str()).collect();
                assert_eq!(names, ["Dough", "flour", "Filling", "apples"]);
            }
        }
    }

    #[test]
    fn a_line_put_in_leaves_the_other_lines_their_names() {
        let mut replica = Replica::new([7; 32]);
        let recipe = Typed { ingredients: vec![line("1", "", "onion"), line("2", "", "carrots")], ..typed("Soup") };
        let id = replica.save_recipe(None, &recipe, 1).unwrap();
        let before = replica.recipe(&id).unwrap().ingredients;
        let mut ingredients = before.clone();
        ingredients.insert(1, line("1", "", "leek"));
        ingredients.insert(0, line("", "", "oil"));
        replica.save_recipe(Some(&id), &Typed { ingredients, ..typed("Soup") }, 2).unwrap();
        let after = replica.recipe(&id).unwrap().ingredients;
        assert_eq!(
            after.iter().map(|line| line.name.as_str()).collect::<Vec<_>>(),
            ["oil", "onion", "leek", "carrots"]
        );
        assert_eq!((&after[1], &after[3]), (&before[0], &before[1]));
        let mut ids: Vec<&str> = after.iter().map(|line| line.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn settings_made_on_two_devices_before_they_met_are_all_kept() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        phone.set_recipe_language("Italiano", 1).unwrap();
        laptop.set_recipe_key("sk-ant-api03-abcdefghij1234", 2).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        let items = |replica: &Replica| replica.live_items().filter(|(_, content, _)| content.kind == SETTINGS).count();
        for replica in [&phone, &laptop] {
            let settings = replica.recipe_settings();
            assert_eq!(settings.language, "Italiano");
            assert_eq!((settings.has_key, settings.key_ending.as_str()), (true, "1234"));
            assert_eq!(items(replica), 2);
        }

        // The next setting is made in one of them, and the others stay as they are.
        phone.set_recipe_model("claude-haiku-5-5", 3).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        for replica in [&phone, &laptop] {
            let settings = replica.recipe_settings();
            assert_eq!((settings.language.as_str(), settings.model.as_str()), ("Italiano", "claude-haiku-5-5"));
            assert_eq!((settings.has_key, items(replica)), (true, 2));
        }

        // Set to two things at once, a setting is one of them, the same
        // on both devices, and no copy of the settings is made for it.
        phone.set_recipe_language("Deutsch", 4).unwrap();
        laptop.set_recipe_language("Français", 5).unwrap();
        laptop.set_recipe_model("claude-sonnet-5-5", 5).unwrap();
        converge(&mut laptop, &mut phone, &mut server);
        assert_eq!(phone.recipe_settings(), laptop.recipe_settings());
        let settings = phone.recipe_settings();
        assert!(["Deutsch", "Français"].contains(&settings.language.as_str()));
        assert_eq!((settings.model.as_str(), settings.has_key, items(&phone)), ("claude-sonnet-5-5", true, 2));
        assert!(phone.live_items().all(|(_, content, _)| content.conflict_of.is_none()));
    }

    #[test]
    fn a_forgotten_key_is_kept_in_no_settings_item() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        phone.set_recipe_key("sk-ant-api03-phonephone1111", 1).unwrap();
        laptop.set_recipe_key("sk-ant-api03-laptoplaptop2222", 2).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        // The older of two keys is the one that is used, on both.
        for replica in [&phone, &laptop] {
            assert_eq!(replica.recipe_settings().key_ending, "1111");
        }
        let keys = keys_kept;
        assert_eq!(keys(&laptop).len(), 2);

        laptop.set_recipe_key("", 3).unwrap();
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        for replica in [&phone, &laptop] {
            assert!(!replica.recipe_settings().has_key);
            assert!(keys(replica).is_empty());
        }

        // Forgotten on a device that had not seen the other's yet: the key
        // that is left is one that shows, and can be forgotten in its turn.
        let (mut tablet, mut desk) = (Replica::new([8; 32]), Replica::new([8; 32]));
        let mut other = MemoryServer::default();
        tablet.set_recipe_key("sk-ant-api03-tablettablet3333", 1).unwrap();
        tablet.set_recipe_key("", 2).unwrap();
        desk.set_recipe_key("sk-ant-api03-deskdeskdesk4444", 3).unwrap();
        sync(&mut tablet, &mut other);
        sync(&mut desk, &mut other);
        sync(&mut tablet, &mut other);
        assert_eq!(tablet.recipe_settings().key_ending, "4444");
        tablet.set_recipe_key("", 4).unwrap();
        sync(&mut tablet, &mut other);
        sync(&mut desk, &mut other);
        assert!(!desk.recipe_settings().has_key && keys(&desk).is_empty());
    }

    /// The keys the settings items of a replica hold, whichever is used.
    fn keys_kept(replica: &Replica) -> Vec<String> {
        replica
            .live_items()
            .filter(|(_, content, _)| content.kind == SETTINGS)
            .filter_map(|(_, content, _)| content.fields.get("key").and_then(Value::as_str).map(String::from))
            .filter(|key| !key.is_empty())
            .collect()
    }

    /// Two devices of one account that have each made a settings item
    /// before they first met, and have met since: the phone set `first`,
    /// the laptop then the key.
    fn met(first: impl Fn(&mut Replica)) -> (MemoryServer, Replica, Replica) {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        first(&mut phone);
        laptop.set_recipe_key("sk-ant-api03-abcdefghij1234", 2).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        for replica in [&phone, &laptop] {
            assert_eq!(replica.recipe_settings().key_ending, "1234");
        }
        (server, phone, laptop)
    }

    /// Syncs two devices until neither has anything left to say, the
    /// first of them first.
    fn converge(first: &mut Replica, second: &mut Replica, server: &mut MemoryServer) {
        for _ in 0..3 {
            sync(first, server);
            sync(second, server);
        }
    }

    #[test]
    fn a_key_forgotten_on_one_device_stays_forgotten_whatever_another_sets() {
        // The phone forgets the key while the laptop, which has not heard
        // of that, sets something else. Whichever of them syncs first, the
        // key is gone from both, and from every item.
        type Change = fn(&mut Replica);
        let others: [(&str, Change, Change); 3] = [
            (
                "the language, where the phone had set it",
                |phone| phone.set_recipe_language("Italiano", 1).unwrap(),
                |laptop| laptop.set_recipe_language("Français", 4).unwrap(),
            ),
            (
                "the model, which nobody had set",
                |phone| phone.set_recipe_language("Italiano", 1).unwrap(),
                |laptop| laptop.set_recipe_model("claude-haiku-5-5", 4).unwrap(),
            ),
            (
                "the language, where the phone had set a key of its own too",
                |phone| {
                    phone.set_recipe_language("Italiano", 1).unwrap();
                    phone.set_recipe_key("sk-ant-api03-abcdefghij1234", 1).unwrap();
                },
                |laptop| laptop.set_recipe_language("Français", 4).unwrap(),
            ),
        ];
        for (what, first, other) in others {
            for phone_first in [true, false] {
                let (mut server, mut phone, mut laptop) = met(first);
                phone.set_recipe_key("", 3).unwrap();
                assert!(!phone.recipe_settings().has_key, "{what}");
                other(&mut laptop);
                if phone_first {
                    converge(&mut phone, &mut laptop, &mut server);
                } else {
                    converge(&mut laptop, &mut phone, &mut server);
                }
                for replica in [&phone, &laptop] {
                    let settings = replica.recipe_settings();
                    assert!(
                        !settings.has_key && settings.key_ending.is_empty(),
                        "{what}, the phone first: {phone_first}"
                    );
                    assert!(keys_kept(replica).is_empty(), "{what}, the phone first: {phone_first}");
                    assert_ne!(settings.language, "English", "{what}");
                }
                assert_eq!(phone.recipe_settings(), laptop.recipe_settings(), "{what}");
                // What the laptop set holds as well.
                let settings = laptop.recipe_settings();
                assert!(settings.language == "Français" || settings.model == "claude-haiku-5-5", "{what}");
            }
        }
    }

    #[test]
    fn a_key_typed_while_another_device_forgets_the_old_one_is_kept() {
        // The one way a key is there after it was forgotten: somebody
        // typed one, on a device that had not heard of the forgetting.
        for phone_first in [true, false] {
            let (mut server, mut phone, mut laptop) = met(|phone| phone.set_recipe_language("Italiano", 1).unwrap());
            phone.set_recipe_key("", 3).unwrap();
            laptop.set_recipe_key("sk-ant-api03-anotherkey5678", 4).unwrap();
            if phone_first {
                converge(&mut phone, &mut laptop, &mut server);
            } else {
                converge(&mut laptop, &mut phone, &mut server);
            }
            for replica in [&phone, &laptop] {
                assert_eq!(replica.recipe_settings().key_ending, "5678");
                assert_eq!(keys_kept(replica), ["sk-ant-api03-anotherkey5678"]);
                assert!(replica.live_items().all(|(_, content, _)| content.conflict_of.is_none()));
            }
            // Forgotten where both have it, it is gone from both.
            laptop.set_recipe_key("", 5).unwrap();
            converge(&mut laptop, &mut phone, &mut server);
            for replica in [&phone, &laptop] {
                assert!(!replica.recipe_settings().has_key && keys_kept(replica).is_empty());
            }
        }
    }

    #[test]
    fn recipe_keys_follow_the_provider_across_devices_and_are_forgotten_separately() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        let text = Scan { source: Origin::Text, text: "Soup".into(), ..Scan::default() };
        let claude = "sk-ant-test-old1111";
        let openai = "sk-proj-test-new2222";
        phone.set_recipe_key(claude, 1).unwrap();
        phone.set_recipe_model("gpt-5.4-mini", 2).unwrap();
        assert!(!phone.recipe_settings().has_key);
        assert!(phone.scan_request(&text, false).is_err());
        assert!(phone.set_recipe_key(claude, 3).is_err());
        phone.set_recipe_key(openai, 4).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        assert_eq!(laptop.recipe_settings().key_ending, "2222");
        let request = laptop.scan_request(&text, true).unwrap();
        assert_eq!(request.url, "https://api.openai.com/v1/responses");
        assert!(request.headers.iter().any(|h| h.name == "authorization" && h.value == format!("Bearer {openai}")));
        assert!(!serde_json::to_string(&request).unwrap().contains(claude));
        assert!(!laptop.export_recipes_json().contains(openai));
        laptop.set_recipe_model("gpt-5.4", 5).unwrap();
        assert_eq!(laptop.recipe_settings().key_ending, "2222");
        laptop.set_recipe_key("", 6).unwrap();
        phone.set_recipe_language("Italiano", 7).unwrap();
        sync(&mut laptop, &mut server);
        sync(&mut phone, &mut server);
        assert!(!phone.recipe_settings().has_key);
        phone.set_recipe_model("claude-haiku-5-5", 8).unwrap();
        assert!(phone.set_recipe_key(openai, 9).is_err());
        assert_eq!(phone.recipe_settings().key_ending, "1111");
        assert!(phone.scan_request(&text, false).unwrap().headers.iter().any(|h| h.value == claude));
    }

    #[test]
    fn settings_start_with_english_and_keep_the_key_to_themselves() {
        let mut replica = Replica::new([7; 32]);
        let start = replica.recipe_settings();
        assert_eq!((start.language.as_str(), start.model.as_str()), ("English", "claude-opus-5-5"));
        assert!(!start.has_key && start.key_ending.is_empty());

        replica.set_recipe_language(" Deutsch ", 1).unwrap();
        replica.set_recipe_model("claude-haiku-5-5", 2).unwrap();
        replica.set_recipe_key("  sk-ant-api03-abcdefghij1234\n", 3).unwrap();
        let set = replica.recipe_settings();
        assert_eq!((set.language.as_str(), set.model.as_str()), ("Deutsch", "claude-haiku-5-5"));
        assert_eq!((set.has_key, set.key_ending.as_str()), (true, "1234"));
        // One item holds them all, and what is said of them does not hold the key.
        assert_eq!(replica.live_items().filter(|(_, content, _)| content.kind == SETTINGS).count(), 1);
        assert!(!serde_json::to_string(&set).unwrap().contains("abcdefghij"));
        assert!(!replica.export_recipes_json().contains("abcdefghij"));

        assert!(refused(replica.set_recipe_language("", 4)).contains("language"));
        assert!(refused(replica.set_recipe_model("gpt", 4)).contains("models"));
        assert!(refused(replica.set_recipe_key("two words", 4)).contains("API key"));
        // An empty key forgets the one there was.
        replica.set_recipe_key("", 5).unwrap();
        assert!(!replica.recipe_settings().has_key);
        // A model chosen on a device that knows more is kept and used.
        replica.set_recipe_setting("model", "claude-next", 6).unwrap();
        let settings = replica.recipe_settings();
        assert_eq!((settings.model.as_str(), settings.model_available), ("claude-next", true));
    }

    #[test]
    fn a_copy_of_all_recipes_says_what_they_are() {
        let mut replica = Replica::new([7; 32]);
        replica.save_recipe(None, &pancakes(), 1_700_000_000_000).unwrap();
        let binned = replica.save_recipe(None, &typed("Gone"), 2).unwrap();
        replica.trash_recipe(&binned, 3).unwrap();
        let copy: Value = serde_json::from_str(&replica.export_recipes_json()).unwrap();
        assert_eq!((copy["format"].as_str(), copy["version"].as_u64()), (Some("myrecipes"), Some(1)));
        let recipes = copy["recipes"].as_array().unwrap();
        assert_eq!(recipes.len(), 1);
        assert_eq!(recipes[0]["title"], "Pancakes");
        assert_eq!(
            recipes[0]["ingredients"][1],
            json!({"heading": false, "amount": "250", "unit": "g", "name": "flour", "note": ""})
        );
        assert_eq!(recipes[0]["prepMinutes"], 10);
        assert_eq!(recipes[0]["origin"], "paper");
        assert!(recipes[0]["created"].as_str().unwrap().starts_with("2023-11-14"));
    }

    #[test]
    fn a_sync_says_what_happened_to_recipes_alone() {
        let mut server = MemoryServer::default();
        let (mut phone, mut laptop) = (Replica::new([7; 32]), Replica::new([7; 32]));
        let id = phone.save_recipe(None, &typed("Stew"), 1).unwrap();
        sync(&mut phone, &mut server);
        sync(&mut laptop, &mut server);
        phone.save_recipe(Some(&id), &typed("Beef stew"), 2).unwrap();
        laptop.save_recipe(Some(&id), &typed("Bean stew"), 3).unwrap();
        sync(&mut phone, &mut server);
        let request = laptop.begin_sync().unwrap();
        let outcome = laptop.finish_sync(&server.sync(&request)).unwrap();
        assert!(laptop.recipe_sync_notice(&outcome).contains("two devices"));
        assert_eq!(laptop.recipes("", "").len(), 2);
        assert!(is_theirs("recipe") && is_theirs("recipephoto") && is_theirs("recipesettings") && !is_theirs("book"));
    }
}
