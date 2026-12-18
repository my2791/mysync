//! How recipes are put in order, searched and kept as views: the order a
//! cook chooses, a search made of conditions on what a recipe says, and a
//! search saved under a name.
//!
//! A search is the same tree the notes and the books have
//! (`notes::Query`), over what a recipe has instead: a group joins its
//! lines with AND or OR, and a line looks at one field.

use super::{one_line, Origin, Recipe};
use crate::merge::Fields;
use crate::notes::{clean_tag, Cmp, Op};
use crate::{Error, Replica, Result};
use serde::Serialize;
use serde_json::Value;

/// A search saved under a name.
pub(super) const VIEW: &str = "recipeview";
/// How deep a search goes at most, as a search of the books does.
pub use crate::books::QUERY_DEPTH;
const NAME_LENGTH: usize = 60;

/// The order recipes are listed in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Title,
    /// By when the recipe was added.
    Added,
    /// By how long it takes, getting ready and cooking together.
    Time,
    /// By what a serving holds.
    Calories,
}

impl Sort {
    /// The order of that name; by title for any other.
    pub fn named(name: &str) -> Sort {
        match name {
            "added" => Sort::Added,
            "time" => Sort::Time,
            "calories" => Sort::Calories,
            _ => Sort::Title,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Sort::Title => "title",
            Sort::Added => "added",
            Sort::Time => "time",
            Sort::Calories => "calories",
        }
    }
}

fn key(recipe: &Recipe, sort: Sort) -> Option<i64> {
    match sort {
        Sort::Title => None,
        Sort::Added => Some(recipe.created_at),
        Sort::Time => recipe.total_minutes.map(i64::from),
        Sort::Calories => recipe.nutrition.map(|nutrition| nutrition.kcal.into()).filter(|kcal| *kcal > 0),
    }
}

/// Recipes in the order asked for. Those that lack what they are sorted
/// by, a recipe without a time among recipes by time, come last whichever
/// way round, by title; so do recipes that are equal in it.
fn sorted(recipes: Vec<Recipe>, sort: Sort, descending: bool) -> Vec<Recipe> {
    let title = |recipe: &Recipe| (recipe.title.to_lowercase(), recipe.id.clone());
    let (mut known, mut unknown): (Vec<(i64, Recipe)>, Vec<Recipe>) = (Vec::new(), Vec::new());
    for recipe in recipes {
        match key(&recipe, sort) {
            Some(key) => known.push((key, recipe)),
            None => unknown.push(recipe),
        }
    }
    known.sort_by(|(a, recipe_a), (b, recipe_b)| {
        let order = if descending { b.cmp(a) } else { a.cmp(b) };
        order.then_with(|| title(recipe_a).cmp(&title(recipe_b)))
    });
    unknown.sort_by_cached_key(title);
    // By title alone, the other way round is Z to A.
    if sort == Sort::Title && descending {
        unknown.reverse();
    }
    known.into_iter().map(|(_, recipe)| recipe).chain(unknown).collect()
}

/// What a line of a search looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    /// Anything written in the recipe.
    Any,
    Title,
    /// What goes into it.
    Ingredient,
    /// How it is made.
    Steps,
    Tag,
    Source,
    Notes,
    /// Where it came from: "typed", "paper", "dish", "text" or "link".
    Origin,
    /// Minutes, getting ready and cooking together.
    Time,
    Servings,
    /// What a serving holds, in kcal.
    Calories,
    /// How many photos are kept with it.
    Photos,
}

impl Field {
    fn named(name: Option<&str>) -> Field {
        match name {
            Some("title") => Field::Title,
            Some("ingredient") => Field::Ingredient,
            Some("steps") => Field::Steps,
            Some("tag") => Field::Tag,
            Some("source") => Field::Source,
            Some("notes") => Field::Notes,
            Some("origin") => Field::Origin,
            Some("time") => Field::Time,
            Some("servings") => Field::Servings,
            Some("calories") => Field::Calories,
            Some("photos") => Field::Photos,
            _ => Field::Any,
        }
    }

    /// Whether the line compares a number rather than looking for words.
    fn counts(self) -> bool {
        matches!(self, Field::Time | Field::Servings | Field::Calories | Field::Photos)
    }
}

fn origin_named(value: &str) -> Option<Origin> {
    let name = value.trim().to_lowercase();
    ["typed", "paper", "dish", "text", "link"].contains(&name.as_str()).then(|| Origin::named(&name))
}

fn origin_name(origin: Origin) -> &'static str {
    match origin {
        Origin::Typed => "Typed in",
        Origin::Paper => "From a page",
        Origin::Dish => "From a dish",
        Origin::Text => "From text",
        Origin::Link => "From a link",
    }
}

/// A search: a tree of conditions on what a recipe says.
///
/// Words match when the field contains them, whatever the case; a tag
/// matches when the recipe carries exactly that one. Time, servings,
/// calories and photos are compared (`cmp`) with the whole number in the
/// value, and a recipe that lacks the number fits no comparison, but for
/// photos: a recipe without any has none. A line without a value, and a
/// group without any, is left out rather than matching nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Query {
    Group {
        op: Op,
        not: bool,
        items: Vec<Query>,
    },
    Cond {
        field: Field,
        /// Set on the lines that compare a number, and only on those.
        #[serde(skip_serializing_if = "Option::is_none")]
        cmp: Option<Cmp>,
        not: bool,
        value: String,
    },
}

fn number(value: &str) -> Option<usize> {
    value.trim().parse().ok()
}

impl Query {
    /// A stored search, checked; `None` when it is not one. Parts that make
    /// no sense are dropped, and whatever is unknown reads as the default.
    /// A search that goes deeper than searches go is none.
    pub fn parse(json: &str) -> Option<Query> {
        Query::of(&serde_json::from_str(json).ok()?)
    }

    /// The same, of JSON that is already read.
    pub fn of(value: &Value) -> Option<Query> {
        if Query::too_deep(value) {
            return None;
        }
        let query = Query::tidy(value)?;
        matches!(query, Query::Group { .. }).then_some(query)
    }

    /// Whether a search has something in it deeper than searches go.
    pub fn too_deep(value: &Value) -> bool {
        fn deepest(node: &Value, depth: usize) -> usize {
            let items = node.get("items").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            // No need to go on once it is too deep: what was sent may go any depth.
            if depth > QUERY_DEPTH {
                return depth;
            }
            items.iter().map(|item| deepest(item, depth + 1)).max().unwrap_or(depth)
        }
        deepest(value, 0) > QUERY_DEPTH
    }

    fn tidy(node: &Value) -> Option<Query> {
        let not = node.get("not").and_then(Value::as_bool).unwrap_or(false);
        match node.get("kind")?.as_str()? {
            "group" => Some(Query::Group {
                op: if node.get("op").and_then(Value::as_str) == Some("or") { Op::Or } else { Op::And },
                not,
                items: node.get("items")?.as_array()?.iter().filter_map(Query::tidy).collect(),
            }),
            "cond" => {
                let field = Field::named(node.get("field").and_then(Value::as_str));
                let cmp = field.counts().then(|| match node.get("cmp").and_then(Value::as_str) {
                    Some("lt") => Cmp::Lt,
                    Some("gt") => Cmp::Gt,
                    Some("le") => Cmp::Le,
                    Some("ge") => Cmp::Ge,
                    _ => Cmp::Eq,
                });
                Some(Query::Cond { field, cmp, not, value: node.get("value")?.as_str()?.into() })
            }
            _ => None,
        }
    }

    /// Whether the search has no line with a value yet.
    pub fn is_blank(&self) -> bool {
        match self {
            Query::Group { items, .. } => items.iter().all(Query::is_blank),
            Query::Cond { field, value, .. } if field.counts() => number(value).is_none(),
            Query::Cond { field: Field::Origin, value, .. } => origin_named(value).is_none(),
            Query::Cond { value, .. } => value.trim().is_empty(),
        }
    }

    pub fn matches(&self, recipe: &Recipe) -> bool {
        self.evaluate(recipe) != Some(false)
    }

    /// `None` when this part says nothing.
    fn evaluate(&self, recipe: &Recipe) -> Option<bool> {
        let (result, not) = match self {
            Query::Group { op, not, items } => {
                let mut parts = items.iter().filter_map(|item| item.evaluate(recipe)).peekable();
                parts.peek()?;
                (if *op == Op::Or { parts.any(|part| part) } else { parts.all(|part| part) }, not)
            }
            Query::Cond { field, cmp, not, value } if field.counts() => {
                let wanted = number(value)?;
                let have: Option<usize> = match field {
                    Field::Time => recipe.total_minutes.map(|minutes| minutes as usize),
                    Field::Servings => recipe.servings.map(|servings| servings as usize),
                    Field::Calories => recipe.nutrition.map(|nutrition| nutrition.kcal as usize).filter(|n| *n > 0),
                    _ => Some(recipe.photos),
                };
                (have.is_some_and(|have| cmp.unwrap_or(Cmp::Eq).holds(have, wanted)), not)
            }
            Query::Cond { field: Field::Origin, not, value, .. } => (recipe.origin == origin_named(value)?, not),
            Query::Cond { field, not, value, .. } => {
                let value = value.trim().to_lowercase();
                if value.is_empty() {
                    return None;
                }
                let within = |text: &str| text.to_lowercase().contains(&value);
                let found = match field {
                    Field::Tag => recipe.tags.contains(&clean_tag(&value)),
                    Field::Title => within(&recipe.title),
                    Field::Ingredient => recipe.ingredients.iter().any(|ingredient| {
                        !ingredient.heading && (within(&ingredient.name) || within(&ingredient.note))
                    }),
                    Field::Steps => recipe.steps.iter().any(|step| within(step)),
                    Field::Source => within(&recipe.source),
                    Field::Notes => within(&recipe.notes),
                    _ => recipe.has(&[value]),
                };
                (found, not)
            }
        };
        Some(result != *not)
    }

    /// The search in words: ingredient: “lentils” AND NOT (minutes > 45 OR tag: dessert).
    pub fn describe(&self) -> String {
        self.words(true)
    }

    fn words(&self, top: bool) -> String {
        if self.is_blank() {
            return String::new();
        }
        let (text, not) = match self {
            Query::Group { op, not, items } => {
                let parts: Vec<String> =
                    items.iter().map(|item| item.words(false)).filter(|part| !part.is_empty()).collect();
                let text = parts.join(if *op == Op::Or { " OR " } else { " AND " });
                (if parts.len() > 1 && (*not || !top) { format!("({text})") } else { text }, not)
            }
            Query::Cond { field, cmp, not, value } => {
                let value = value.trim();
                let sign = cmp.unwrap_or(Cmp::Eq).sign();
                let text = match field {
                    Field::Time => format!("minutes {sign} {value}"),
                    Field::Servings => format!("servings {sign} {value}"),
                    Field::Calories => format!("kcal {sign} {value}"),
                    Field::Photos => format!("photos {sign} {value}"),
                    Field::Origin => format!("origin: {}", origin_named(value).map(origin_name).unwrap_or_default()),
                    Field::Tag => format!("tag: {}", clean_tag(value)),
                    Field::Any => format!("“{value}”"),
                    Field::Title => format!("title: “{value}”"),
                    Field::Ingredient => format!("ingredient: “{value}”"),
                    Field::Steps => format!("steps: “{value}”"),
                    Field::Source => format!("source: “{value}”"),
                    Field::Notes => format!("notes: “{value}”"),
                };
                (text, not)
            }
        };
        if *not {
            format!("NOT {text}")
        } else {
            text
        }
    }
}

/// Which recipes to list, and in which order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// Those that carry this tag, where one is named.
    pub tag: String,
    /// Those with every word of this somewhere in them.
    pub text: String,
    /// Those a search finds.
    pub query: Option<Query>,
    pub sort: Sort,
    /// The other way round: Z to A, the longest first.
    pub descending: bool,
}

impl Listing {
    /// A listing as the browser asks for one: `{ tag, text, query, sort,
    /// descending }`, all of it optional. A `query` that is no search is
    /// an error rather than every recipe.
    pub fn parse(json: &str) -> Result<Listing> {
        let asked: Value =
            serde_json::from_str(json).map_err(|_| Error::Refused("that is no list of recipes to ask for".into()))?;
        let text = |name: &str| asked.get(name).and_then(Value::as_str).unwrap_or_default();
        let query = match asked.get("query").filter(|query| !query.is_null()) {
            Some(query) => Some(Query::of(query).ok_or_else(|| Error::Refused("that is no search".into()))?),
            None => None,
        };
        Ok(Listing {
            tag: text("tag").into(),
            text: text("text").into(),
            query,
            sort: Sort::named(text("sort")),
            descending: asked.get("descending").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// What a form says of a view: its name, its search as JSON, and the order
/// its recipes are shown in. What is `None` the form left as it found it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypedView {
    pub name: Option<String>,
    pub query: Option<String>,
    pub sort: Option<Sort>,
    pub descending: Option<bool>,
}

impl TypedView {
    /// A view with all of it said.
    pub fn whole(name: &str, query_json: &str, sort: Sort, descending: bool) -> TypedView {
        TypedView {
            name: Some(name.into()),
            query: Some(query_json.into()),
            sort: Some(sort),
            descending: Some(descending),
        }
    }

    /// A view as the browser writes one: `{ name, query, sort, descending }`,
    /// each of them left out when the form did not touch it.
    pub fn parse(json: &str) -> Result<TypedView> {
        let typed: Value = serde_json::from_str(json).map_err(|_| Error::Refused("that is no view".into()))?;
        Ok(TypedView {
            name: typed.get("name").and_then(Value::as_str).map(String::from),
            query: typed.get("query").filter(|query| !query.is_null()).map(Value::to_string),
            sort: typed.get("sort").and_then(Value::as_str).map(Sort::named),
            descending: typed.get("descending").and_then(Value::as_bool),
        })
    }
}

/// A saved search. `query` is `None` when what was stored cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    pub query: Option<Query>,
    /// The search in words.
    pub description: String,
    /// How many recipes it finds.
    pub count: usize,
    /// The order its recipes are shown in.
    pub sort: Sort,
    pub descending: bool,
}

impl Replica {
    /// The recipes that are not in the bin and fit the listing, in its order.
    pub fn list_recipes(&self, listing: &Listing) -> Vec<Recipe> {
        let tag = clean_tag(&listing.tag);
        let words: Vec<String> = listing.text.split_whitespace().map(str::to_lowercase).collect();
        let fits = |recipe: &Recipe| {
            recipe.trashed_at.is_none()
                && (tag.is_empty() || recipe.tags.contains(&tag))
                && recipe.has(&words)
                && listing.query.as_ref().is_none_or(|query| query.matches(recipe))
        };
        sorted(self.every_recipe().into_iter().filter(fits).collect(), listing.sort, listing.descending)
    }

    fn recipe_view_fields(&self, id: &str) -> Option<Fields> {
        let item = self.live_items().find(|(other, content, _)| *other == id && content.kind == VIEW);
        item.map(|(_, content, _)| content.fields.clone())
    }

    /// The saved searches, by name, each with how many recipes it finds.
    pub fn recipe_views(&self) -> Vec<SavedView> {
        let recipes: Vec<Recipe> =
            self.every_recipe().into_iter().filter(|recipe| recipe.trashed_at.is_none()).collect();
        let mut views: Vec<SavedView> = self
            .live_items()
            .filter(|(_, content, _)| content.kind == VIEW)
            .map(|(id, content, _)| {
                let string = |name: &str| content.fields.get(name).and_then(Value::as_str).unwrap_or_default();
                let query = Query::parse(string("query"));
                let count = |query: &Query| recipes.iter().filter(|recipe| query.matches(recipe)).count();
                SavedView {
                    id: id.into(),
                    name: string("name").into(),
                    description: query.as_ref().map(Query::describe).unwrap_or_default(),
                    count: query.as_ref().map_or(0, count),
                    query,
                    sort: Sort::named(string("sort")),
                    descending: content.fields.get("descending").and_then(Value::as_bool).unwrap_or(false),
                }
            })
            .collect();
        views.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        views
    }

    /// Saves a search under a name, with the order its recipes are shown
    /// in; `id` names the view to change, and of that view only what
    /// `typed` says is written. A new view needs a name and a search.
    /// Gives back the view's id.
    pub fn save_recipe_view(&mut self, id: Option<&str>, typed: &TypedView, now: i64) -> Result<String> {
        let mut fields = match id {
            Some(id) => self.recipe_view_fields(id).ok_or(Error::NotFound(id.into()))?,
            None => Fields::new(),
        };
        if id.is_none() || typed.name.is_some() {
            let name: String = one_line(typed.name.as_deref().unwrap_or_default()).chars().take(NAME_LENGTH).collect();
            if name.is_empty() {
                return Err(Error::Refused("a view needs a name".into()));
            }
            fields.insert("name".into(), name.into());
        }
        if id.is_none() || typed.query.is_some() {
            let read: Option<Value> = typed.query.as_deref().and_then(|json| serde_json::from_str(json).ok());
            if read.as_ref().is_some_and(Query::too_deep) {
                return Err(Error::Refused(format!("a search goes {QUERY_DEPTH} groups deep at most")));
            }
            let query = read.as_ref().and_then(Query::of).filter(|query| !query.is_blank());
            let query = query.ok_or_else(|| Error::Refused("a view needs a search that says something".into()))?;
            // As it was read, without what made no sense in it.
            fields.insert("query".into(), serde_json::to_string(&query).unwrap_or_default().into());
        }
        if id.is_none() || typed.sort.is_some() {
            fields.insert("sort".into(), typed.sort.unwrap_or_default().name().into());
        }
        if id.is_none() || typed.descending.is_some() {
            fields.insert("descending".into(), typed.descending.unwrap_or(false).into());
        }
        match id {
            Some(id) => self.update(id, fields, now).map(|_| id.to_string()),
            None => self.create(VIEW, fields, now),
        }
    }

    /// Deletes a view for good. Only a view: the recipes it shows are not touched.
    pub fn delete_recipe_view(&mut self, id: &str, now: i64) -> Result<()> {
        self.recipe_view_fields(id).ok_or(Error::NotFound(id.into()))?;
        self.delete(id, now)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ingredient, Nutrition, Typed};
    use super::*;
    use serde_json::json;

    fn kitchen() -> Replica {
        let mut replica = Replica::new([7; 32]);
        let ingredient = |name: &str| Ingredient { name: name.into(), ..Ingredient::default() };
        let recipes = [
            Typed {
                title: "Lentil soup".into(),
                tags: vec!["soup".into(), "vegan".into()],
                ingredients: vec![ingredient("red lentils"), ingredient("carrots")],
                steps: vec!["Simmer until soft.".into()],
                prep_minutes: Some(10),
                cook_minutes: Some(30),
                servings: Some(4),
                nutrition: Some(Nutrition { kcal: 280, ..Nutrition::default() }),
                ..Typed::default()
            },
            Typed {
                title: "apple pie".into(),
                tags: vec!["dessert".into()],
                ingredients: vec![ingredient("apples"), ingredient("butter")],
                source: "Grandma".into(),
                cook_minutes: Some(60),
                nutrition: Some(Nutrition { kcal: 410, ..Nutrition::default() }),
                origin: Some(Origin::Paper),
                ..Typed::default()
            },
            Typed {
                title: "Carrot salad".into(),
                tags: vec!["vegan".into()],
                ingredients: vec![ingredient("carrots"), ingredient("lemon")],
                notes: "Best the next day.".into(),
                prep_minutes: Some(15),
                origin: Some(Origin::Dish),
                ..Typed::default()
            },
            Typed { title: "Zabaglione".into(), ..Typed::default() },
        ];
        for (at, recipe) in recipes.iter().enumerate() {
            replica.save_recipe(None, recipe, at as i64 + 1).unwrap();
        }
        replica
    }

    fn titles(recipes: Vec<Recipe>) -> Vec<String> {
        recipes.into_iter().map(|recipe| recipe.title).collect()
    }

    fn found(replica: &Replica, query: Value) -> Vec<String> {
        let listing = Listing { query: Some(Query::of(&query).unwrap()), ..Listing::default() };
        titles(replica.list_recipes(&listing))
    }

    fn cond(field: &str, value: &str) -> Value {
        json!({ "kind": "cond", "field": field, "value": value })
    }

    fn all(items: Vec<Value>) -> Value {
        json!({ "kind": "group", "op": "and", "items": items })
    }

    #[test]
    fn recipes_are_listed_in_the_order_asked_for() {
        let replica = kitchen();
        let listed =
            |sort, descending| titles(replica.list_recipes(&Listing { sort, descending, ..Listing::default() }));
        assert_eq!(listed(Sort::Title, false), ["apple pie", "Carrot salad", "Lentil soup", "Zabaglione"]);
        assert_eq!(listed(Sort::Title, true), ["Zabaglione", "Lentil soup", "Carrot salad", "apple pie"]);
        assert_eq!(listed(Sort::Added, true), ["Zabaglione", "Carrot salad", "apple pie", "Lentil soup"]);
        // What has no time comes last, whichever way round.
        assert_eq!(listed(Sort::Time, false), ["Carrot salad", "Lentil soup", "apple pie", "Zabaglione"]);
        assert_eq!(listed(Sort::Time, true), ["apple pie", "Lentil soup", "Carrot salad", "Zabaglione"]);
        assert_eq!(listed(Sort::Calories, false), ["Lentil soup", "apple pie", "Carrot salad", "Zabaglione"]);
        assert_eq!((Sort::named("time"), Sort::named("nothing")), (Sort::Time, Sort::Title));
    }

    #[test]
    fn a_tag_and_words_narrow_the_list() {
        let replica = kitchen();
        assert_eq!(titles(replica.recipes("Vegan", "")), ["Carrot salad", "Lentil soup"]);
        // Words are looked for in the ingredients and the steps too.
        assert_eq!(titles(replica.recipes("", "carrots")), ["Carrot salad", "Lentil soup"]);
        assert_eq!(titles(replica.recipes("", "simmer SOFT")), ["Lentil soup"]);
        assert_eq!(titles(replica.recipes("vegan", "lemon")), ["Carrot salad"]);
        assert!(replica.recipes("", "truffle").is_empty());
    }

    #[test]
    fn a_search_looks_at_what_a_recipe_says() {
        let replica = kitchen();
        assert_eq!(found(&replica, all(vec![cond("ingredient", "CARROT")])), ["Carrot salad", "Lentil soup"]);
        assert_eq!(found(&replica, all(vec![cond("title", "pie")])), ["apple pie"]);
        assert_eq!(found(&replica, all(vec![cond("tag", "Dessert")])), ["apple pie"]);
        assert_eq!(found(&replica, all(vec![cond("source", "grandma")])), ["apple pie"]);
        assert_eq!(found(&replica, all(vec![cond("notes", "next day")])), ["Carrot salad"]);
        assert_eq!(found(&replica, all(vec![cond("steps", "simmer")])), ["Lentil soup"]);
        assert_eq!(found(&replica, all(vec![cond("origin", "Dish")])), ["Carrot salad"]);
        assert_eq!(found(&replica, all(vec![cond("origin", "typed")])), ["Lentil soup", "Zabaglione"]);

        let count = |field: &str, cmp: &str, value: &str| {
            all(vec![json!({ "kind": "cond", "field": field, "cmp": cmp, "value": value })])
        };
        assert_eq!(found(&replica, count("time", "le", "40")), ["Carrot salad", "Lentil soup"]);
        assert_eq!(found(&replica, count("calories", "gt", "300")), ["apple pie"]);
        assert_eq!(found(&replica, count("servings", "eq", "4")), ["Lentil soup"]);
        // A recipe without photos has none of them; one without a time has no time to compare.
        assert_eq!(found(&replica, count("photos", "eq", "0")).len(), 4);
        assert_eq!(found(&replica, count("time", "ge", "0")).len(), 3);

        let both = all(vec![
            cond("tag", "vegan"),
            json!({ "kind": "cond", "field": "ingredient", "not": true, "value": "lentils" }),
        ]);
        assert_eq!(found(&replica, both.clone()), ["Carrot salad"]);
        assert_eq!(Query::of(&both).unwrap().describe(), "tag: vegan AND NOT ingredient: “lentils”");
        let either =
            json!({ "kind": "group", "op": "or", "items": [count("time", "gt", "45"), cond("origin", "dish")] });
        assert_eq!(found(&replica, either.clone()), ["apple pie", "Carrot salad"]);
        assert_eq!(Query::of(&either).unwrap().describe(), "minutes > 45 OR origin: From a dish");
        // A line without a value says nothing, and so does a search of such lines.
        let blank = all(vec![cond("title", " "), cond("origin", "nowhere"), count("time", "lt", "soon")]);
        assert!(Query::of(&blank).unwrap().is_blank());
        assert_eq!(found(&replica, blank).len(), 4);
    }

    #[test]
    fn a_search_is_saved_under_a_name() {
        let mut replica = kitchen();
        let quick = all(vec![json!({ "kind": "cond", "field": "time", "cmp": "le", "value": "40" })]).to_string();
        let id = replica.save_recipe_view(None, &TypedView::whole("  Quick ", &quick, Sort::Time, false), 10).unwrap();
        let view = &replica.recipe_views()[0];
        assert_eq!((view.name.as_str(), view.count, view.sort), ("Quick", 2, Sort::Time));
        assert_eq!(view.description, "minutes ≤ 40");
        // Only what the form says is written.
        let renamed = TypedView { name: Some("Fast".into()), ..TypedView::default() };
        replica.save_recipe_view(Some(&id), &renamed, 11).unwrap();
        let view = &replica.recipe_views()[0];
        assert_eq!((view.name.as_str(), view.count, view.sort), ("Fast", 2, Sort::Time));
        // A view needs a name and a search that says something.
        let nameless = TypedView::whole(" ", &quick, Sort::Title, false);
        assert!(matches!(replica.save_recipe_view(None, &nameless, 12), Err(Error::Refused(_))));
        let blank = TypedView::whole("Blank", &all(vec![cond("title", "")]).to_string(), Sort::Title, false);
        assert!(matches!(replica.save_recipe_view(None, &blank, 12), Err(Error::Refused(_))));
        // It is in a copy of all recipes, and goes without taking a recipe along.
        assert!(replica.export_recipes_json().contains("\"search\": \"minutes ≤ 40\""));
        replica.delete_recipe_view(&id, 13).unwrap();
        assert!(replica.recipe_views().is_empty());
        assert_eq!(replica.recipe_counts().recipes, 4);
        assert!(matches!(replica.delete_recipe_view(&id, 14), Err(Error::NotFound(_))));
    }

    #[test]
    fn a_listing_is_read_as_the_browser_writes_it() {
        let listing = Listing::parse(r#"{"tag":"vegan","text":"carrot","sort":"time","descending":true}"#).unwrap();
        assert_eq!((listing.tag.as_str(), listing.text.as_str()), ("vegan", "carrot"));
        assert_eq!((listing.sort, listing.descending, listing.query), (Sort::Time, true, None));
        assert_eq!(Listing::parse("{}").unwrap(), Listing::default());
        assert!(Listing::parse(r#"{"query":{"kind":"cond"}}"#).is_err());
        assert!(Listing::parse("nothing").is_err());
        assert!(TypedView::parse(r#"{"name":"A"}"#).unwrap().query.is_none());
    }
}
